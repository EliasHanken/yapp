// The window of the trial of a program's sound: what to do now, and a button for each answer.
import AppKit
import SwiftUI

@main
struct Trial: App {
    @NSApplicationDelegateAdaptor private var end: End
    @StateObject private var talk = Talk()

    init() {
        // In the Terminal instead: this program becomes the trial, which talks there.
        if CommandLine.arguments.contains("terminal") {
            execv(Trial.program.path, [strdup(Trial.program.path), nil])
            fatalError("the trial isn't there")
        }
    }

    static var program: URL {
        Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/trial")
    }

    var body: some Scene {
        Window("Sound trial 4", id: "trial") {
            Step(talk: talk).frame(width: 480).padding(24)
                .onAppear {
                    end.talk = talk
                    talk.begin(Trial.program, ["window"])
                    NSApp.activate(ignoringOtherApps: true)
                }
        }
        .windowResizability(.contentSize)
    }
}

/// Closing the window ends the trial.
@MainActor
final class End: NSObject, NSApplicationDelegate {
    var talk: Talk?
    func applicationShouldTerminateAfterLastWindowClosed(_ app: NSApplication) -> Bool { true }
    func applicationWillTerminate(_ notification: Notification) { talk?.stop() }
}

struct Step: View {
    @ObservedObject var talk: Talk
    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(talk.words).font(.title2).fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
            ForEach(Array(talk.answers.enumerated()), id: \.offset) { number, answer in
                Button(answer) { talk.answer(number) }
                    .controlSize(.large)
                    // Return is the answer where there is only one.
                    .keyboardShortcut(talk.answers.count == 1 ? .defaultAction : nil)
            }
            if talk.isOver {
                Button("Close") { NSApp.terminate(nil) }.keyboardShortcut(.defaultAction)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
