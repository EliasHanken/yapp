// What the trial of a program's sound (crates/media-livekit/examples/program_sound.rs) says and
// is answered, for the window. The trial is a program of its own, started here; it writes a line
// for each thing, with tabs in it: `tell` and words, `ask` and words and answers, `over` and words.
import Foundation

@MainActor
final class Talk: ObservableObject {
    @Published private(set) var words = "Starting…"
    @Published private(set) var answers: [String] = []
    @Published private(set) var isOver = false
    private let trial = Process()
    private let toTrial = Pipe()
    private let fromTrial = Pipe()
    private var unread = Data()

    func begin(_ program: URL, _ arguments: [String]) {
        // Answering one that is gone is no reason to go too.
        signal(SIGPIPE, SIG_IGN)
        trial.executableURL = program
        trial.arguments = arguments
        trial.standardInput = toTrial
        trial.standardOutput = fromTrial
        fromTrial.fileHandleForReading.readabilityHandler = { from in
            let data = from.availableData
            if data.isEmpty { from.readabilityHandler = nil }
            DispatchQueue.main.async { MainActor.assumeIsolated { self.read(data) } }
        }
        do { try trial.run() } catch { end("It couldn't start: \(error.localizedDescription)") }
    }

    func answer(_ number: Int) {
        answers = []
        try? toTrial.fileHandleForWriting.write(contentsOf: Data("\(number)\n".utf8))
    }

    /// Whatever it captures, macOS lets go of with it.
    func stop() {
        if trial.isRunning { trial.terminate() }
    }

    private func read(_ data: Data) {
        if data.isEmpty && !isOver { end("The trial stopped by itself. What it found so far is in result.txt.") }
        unread += data
        while let end = unread.firstIndex(of: 10) {
            let line = String(decoding: unread[unread.startIndex..<end], as: UTF8.self)
            unread = Data(unread[unread.index(after: end)...])
            heard(line.components(separatedBy: "\t"))
        }
    }

    private func heard(_ parts: [String]) {
        guard parts.count > 1 else { return }
        words = parts[1]
        answers = parts[0] == "ask" ? Array(parts[2...]) : []
        if parts[0] == "over" { isOver = true }
    }

    private func end(_ why: String) {
        words = why
        answers = []
        isOver = true
    }
}
