# Text out of speech, on the computer itself

- Status: done 2026-12-31, for "Ask" in [#923](https://github.com/EliasHanken/yapp/issues/923):
  you hold a key in a call and speak, and an agent gets it as text. What macOS has was read from its
  documentation and asked of one Mac (macOS 27.0). No speech was recognized for this note.
- Related: [captions](../plans/2026-12-22-captions.md), which compares models of our own for
  everybody's voice, all the time. This is one's own voice for some seconds.

**The question:** what can make text of your own voice without the sound leaving your computer, and
without a download?

**The short answer:** macOS can, for English on every Mac we know of, with its Speech framework.
Windows and Linux can't. So "Ask" is there on macOS first, and says in one sentence why it isn't
elsewhere. Norwegian takes a newer part of macOS and a download from Apple, once.

| | On the computer for sure | Languages | What it takes |
|---|---|---|---|
| [`SFSpeechRecognizer`][sf], macOS 10.15 | Yes, if we ask for it and check | On the Mac looked at: English (US) only. Not Norwegian, Swedish, Danish, German, French, Spanish or British English | A question macOS asks once, and a reason in Info.plist. About a minute at a time |
| [`SpeechAnalyzer`][sa], macOS 26 | Yes, always | `DictationTranscriber` has Norwegian, Swedish and Danish; `SpeechTranscriber` doesn't | Swift: it can't be called from Rust. A model from Apple for each language |
| [Windows' own][win] | The new one, yes; it's experimental | Not looked into further | Windows 11 24H2 and an app installed as MSIX, which YAPP isn't. The old dictation uses a web service |
| Linux | There's none | | |
| [whisper.cpp][whisper] (MIT) with a model of our own | Yes | Norwegian too | 142 MiB to download and 388 MB of memory for `base`, 466 MiB and 852 MB for `small` |

## What to know about `SFSpeechRecognizer`

- By itself it may send the sound to Apple. [`requiresOnDeviceRecognition`][on-device] keeps it here,
  but it counts only where `supportsOnDeviceRecognition` is true. Both have to be looked at on the
  objects that do the work, right before it starts. If either is false we don't start.
- Asking for the permission without `NSSpeechRecognitionUsageDescription` in Info.plist ends the app.
  So that's looked for first, and without it "Ask" says that it isn't there.
- With Siri and Dictation both off it answers with an error. The error numbers aren't documented.
- After a pause it may begin its text anew, on some versions. We keep what came before. **Not
  tried:** it takes a real voice.

## Recommendation

1. macOS's `SFSpeechRecognizer`, English, behind a port in `client-core` (`speech.rs`), with no new
   dependency and no download. Built.
2. Norwegian with `DictationTranscriber`, in a small Swift part of the Mac app, and Apple's model only
   after a yes in the app. Built, see below.
3. Windows and Linux with a model of our own, together with captions: the same download serves both.

## The Swift part

`crates/media-livekit/swift/Speech.swift` is a library of its own, about 85 kB, for macOS 26 and
later. The app opens it itself where macOS is new enough (`speech/mac/apple.rs`), and isn't linked
with it. So the app still starts on macOS 11, and `scripts/speech-macos.sh --check` refuses one that
wouldn't. It's built where the Mac app is, on the founder's Mac, and takes the macOS 26 SDK. A plain
`cargo build` has no library and so only the older languages.

- A language the older recognizer can do on the Mac is left to it: it needs nothing fetched.
- macOS says whether it has a language's model, but not how large the model is. The question in the
  app says so.
- We looked at which languages it has and whether they were there, on one Mac. **Not tried:** fetching
  a model, and speech.

[sf]: https://developer.apple.com/documentation/speech/sfspeechrecognizer
[sa]: https://developer.apple.com/documentation/speech/speechanalyzer
[on-device]: https://developer.apple.com/documentation/speech/sfspeechrecognitionrequest/requiresondevicerecognition
[win]: https://learn.microsoft.com/en-us/windows/ai/apis/speech-recognition
[whisper]: https://github.com/ggml-org/whisper.cpp
