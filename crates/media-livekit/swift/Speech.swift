// macOS 26's speech recognition for languages SFSpeechRecognizer can't do on the Mac itself, such
// as Norwegian (docs/research/speech-to-text.md). Only Swift can call it, so it's a small library of
// its own beside the app, which opens it on macOS 26 and later and nowhere else
// (../src/speech/mac/apple.rs says what each function does, and calls them all).
//
// SpeechAnalyzer never sends the sound anywhere. Its model for a language comes from Apple, once,
// and only `yapp_speech_fetch` has it fetched. Nothing here stores or logs sound or words.

import AVFoundation
import Foundation
import Speech

/// How it stands with a language here. The numbers are apple.rs's too.
private enum Standing: Int32 {
  case unknown = 0
  case toFetch = 1
  case fetching = 2
  case ready = 3
}

/// How it ended.
private enum End: Int32 {
  case done = 0
  case failed = 1
}

/// What the app gave to have back with each call. The app keeps it valid until the last one.
private struct App: @unchecked Sendable {
  let context: UnsafeMutableRawPointer?
}

public typealias Looked = @convention(c) @Sendable (UnsafeMutableRawPointer?, Int32) -> Void
public typealias Fetched = @convention(c) @Sendable (UnsafeMutableRawPointer?, Int32) -> Void
public typealias Understood =
  @convention(c) @Sendable (UnsafeMutableRawPointer?, UnsafePointer<CChar>?, Int32, Int32) -> Void

private func transcriber(for language: String) async -> DictationTranscriber? {
  let locale = Locale(identifier: language)
  guard let known = await DictationTranscriber.supportedLocale(equivalentTo: locale) else {
    return nil
  }
  return DictationTranscriber(locale: known, preset: .progressiveShortDictation)
}

/// Whether `language` can be understood here. Fetches nothing and asks nobody.
@_cdecl("yapp_speech_look")
public func look(
  _ language: UnsafePointer<CChar>, _ context: UnsafeMutableRawPointer?, _ looked: @escaping Looked
) {
  let language = String(cString: language)
  let app = App(context: context)
  Task {
    guard let transcriber = await transcriber(for: language) else {
      return looked(app.context, Standing.unknown.rawValue)
    }
    let standing: Standing =
      switch await AssetInventory.status(forModules: [transcriber]) {
      case .unsupported: .unknown
      case .supported: .toFetch
      case .downloading: .fetching
      case .installed: .ready
      @unknown default: .unknown
      }
    looked(app.context, standing.rawValue)
  }
}

/// Has macOS fetch Apple's model for `language` and keep it. Only after the person said yes to it.
@_cdecl("yapp_speech_fetch")
public func fetch(
  _ language: UnsafePointer<CChar>, _ context: UnsafeMutableRawPointer?,
  _ fetched: @escaping Fetched
) {
  let language = String(cString: language)
  let app = App(context: context)
  Task {
    var end = End.failed
    if let transcriber = await transcriber(for: language) {
      do {
        let request = try await AssetInventory.assetInstallationRequest(supporting: [transcriber])
        try await request?.downloadAndInstall()
        end = .done
      } catch {}
    }
    fetched(app.context, end.rawValue)
  }
}

/// What waits to be understood, two seconds of it at most: what comes when that's full is lost.
private final class Waiting: @unchecked Sendable {
  let sound: AsyncStream<[Float]>
  private let input: AsyncStream<[Float]>.Continuation
  private let most: Int
  private let lock = NSLock()
  private var count = 0

  init(rate: Double) {
    (sound, input) = AsyncStream<[Float]>.makeStream()
    most = Int(rate * 2)
  }

  func add(_ samples: [Float]) {
    let fits = lock.withLock {
      guard count + samples.count <= most else { return false }
      count += samples.count
      return true
    }
    if fits { input.yield(samples) }
  }

  func taken(_ samples: [Float]) { lock.withLock { count -= samples.count } }

  func ends() { input.finish() }
}

/// What understands one language.
private struct Analysis: Sendable {
  typealias Says = @Sendable (String, Bool) -> Void
  /// Until all that was understood was said.
  let results: @Sendable (@escaping Says) async throws -> Void
  /// Until all sound was given to it, and it knows that there's no more.
  let analyze: @Sendable (Waiting) async throws -> Void
  /// Nothing more is wanted of it.
  let cancel: @Sendable () async -> Void
}

/// One that listens. Sound goes in from one thread, in order.
private final class Listening: @unchecked Sendable {
  private let waiting: Waiting
  private var work: Task<Void, Never>?

  init(language: String, rate: Double, app: App, understood: @escaping Understood) {
    let waiting = Waiting(rate: rate)
    self.waiting = waiting
    work = Task {
      var end = End.failed
      if let analysis = await analysis(of: language, rate) {
        end = await Listening.listen(waiting, analysis) { text, done in
          text.withCString { understood(app.context, $0, done ? 1 : 0, -1) }
        }
      }
      // The last word: the app lets go of what it gave after this, so nobody may be saying
      // anything any more.
      understood(app.context, nil, 0, end.rawValue)
    }
  }

  func hear(_ samples: [Float]) { waiting.add(samples) }

  func finish() { waiting.ends() }

  /// It still says its last word.
  func throwAway() {
    work?.cancel()
    waiting.ends()
  }

  /// Once this is back, `says` isn't called any more, however it ended.
  private static func listen(
    _ waiting: Waiting, _ analysis: Analysis, _ says: @escaping Analysis.Says
  ) async -> End {
    let results = Task { try await analysis.results(says) }
    let end: End
    do {
      try await withTaskCancellationHandler {
        try await analysis.analyze(waiting)
        try Task.checkCancellation()
        try await results.value
      } onCancel: {
        results.cancel()
        Task { await analysis.cancel() }
      }
      end = .done
    } catch {
      results.cancel()
      await analysis.cancel()
      end = .failed
    }
    // Cancelled, it may still be in the middle of a word.
    _ = await results.result
    return end
  }
}

private func analysis(of language: String, _ rate: Double) async -> Analysis? {
  #if YAPP_SPEECH_MADE_UP
    if let madeUp = madeUp(language) { return madeUp }
  #endif
  guard let transcriber = await transcriber(for: language),
    await AssetInventory.status(forModules: [transcriber]) == .installed,
    let mono = AVAudioFormat(
      commonFormat: .pcmFormatFloat32, sampleRate: rate, channels: 1, interleaved: false),
    let format = await SpeechAnalyzer.bestAvailableAudioFormat(
      compatibleWith: [transcriber], considering: mono)
  else { return nil }
  let analyzer = SpeechAnalyzer(modules: [transcriber])
  return Analysis(
    results: { says in
      for try await result in transcriber.results {
        try Task.checkCancellation()
        // What was final before comes no more: each is the next stretch of it.
        says(String(result.text.characters), result.isFinal)
      }
    },
    analyze: { waiting in
      guard let converter = AVAudioConverter(from: mono, to: format) else {
        throw CancellationError()
      }
      let inputs = waiting.sound.compactMap { samples in
        waiting.taken(samples)
        return convert(samples, from: mono, with: converter, to: format)
      }
      let last = try await analyzer.analyzeSequence(inputs)
      try Task.checkCancellation()
      if let last {
        try await analyzer.finalizeAndFinish(through: last)
      } else {
        await analyzer.cancelAndFinishNow()
      }
    },
    cancel: { await analyzer.cancelAndFinishNow() })
}

#if YAPP_SPEECH_MADE_UP
  /// For scripts/speech-macos.sh --test, and in no app: one that says words without a pause until
  /// nothing more is wanted, and one that takes its time and then says how much it heard.
  @_cdecl("yapp_speech_is_made_up")
  public func isMadeUp() {}

  private func madeUp(_ language: String) -> Analysis? {
    let (counted, count) = AsyncStream<Int>.makeStream()
    switch language {
    case "made-up-words":
      return Analysis(
        results: { says in
          for word in 0... {
            says("word \(word)", false)
            if Task.isCancelled { return }
            await Task.yield()
          }
        },
        analyze: { waiting in
          for await samples in waiting.sound { waiting.taken(samples) }
          throw CancellationError()
        },
        cancel: {})
    case "made-up-slow":
      return Analysis(
        results: { says in
          for await all in counted { says("\(all)", true) }
        },
        analyze: { waiting in
          try await Task.sleep(for: .milliseconds(300))
          var all = 0
          for await samples in waiting.sound {
            waiting.taken(samples)
            all += samples.count
          }
          count.yield(all)
          count.finish()
        },
        cancel: { count.finish() })
    default: return nil
    }
  }
#endif

private func convert(
  _ samples: [Float], from mono: AVAudioFormat, with converter: AVAudioConverter,
  to format: AVAudioFormat
) -> AnalyzerInput? {
  let room = Double(samples.count) * format.sampleRate / mono.sampleRate + 64
  guard !samples.isEmpty,
    let from = AVAudioPCMBuffer(
      pcmFormat: mono, frameCapacity: AVAudioFrameCount(samples.count)),
    let into = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(room)),
    let channel = from.floatChannelData
  else { return nil }
  from.frameLength = AVAudioFrameCount(samples.count)
  samples.withUnsafeBufferPointer { said in
    if let start = said.baseAddress { channel[0].update(from: start, count: said.count) }
  }
  var given = false
  let status = converter.convert(to: into, error: nil) { _, status in
    // More of it comes with the next piece: it isn't the end.
    status.pointee = given ? .noDataNow : .haveData
    defer { given = true }
    return given ? nil : from
  }
  return status == .error || into.frameLength == 0 ? nil : AnalyzerInput(buffer: into)
}

/// Begins to listen for `language`, to `rate` samples a second. `understood` gets text, whether
/// that stretch of it is done, and -1; and once, at the end, no text and how it ended.
@_cdecl("yapp_speech_begin")
public func begin(
  _ language: UnsafePointer<CChar>, _ rate: Double, _ context: UnsafeMutableRawPointer?,
  _ understood: @escaping Understood
) -> UnsafeMutableRawPointer {
  let one = Listening(
    language: String(cString: language), rate: rate, app: App(context: context),
    understood: understood)
  return Unmanaged.passRetained(one).toOpaque()
}

@_cdecl("yapp_speech_hear")
public func hear(
  _ one: UnsafeMutableRawPointer, _ samples: UnsafePointer<Float>, _ count: Int
) {
  let said = Array(UnsafeBufferPointer(start: samples, count: count))
  Unmanaged<Listening>.fromOpaque(one).takeUnretainedValue().hear(said)
}

@_cdecl("yapp_speech_finish")
public func finish(_ one: UnsafeMutableRawPointer) {
  Unmanaged<Listening>.fromOpaque(one).takeUnretainedValue().finish()
}

/// Lets go of it, and throws away what it hadn't finished.
@_cdecl("yapp_speech_drop")
public func letGo(_ one: UnsafeMutableRawPointer) {
  Unmanaged<Listening>.fromOpaque(one).takeRetainedValue().throwAway()
}
