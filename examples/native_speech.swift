// One local French utterance. No recording takes place in file mode.
import AVFoundation
import Foundation
import Speech

struct SpeechIssue: LocalizedError {
    let errorDescription: String?
    init(_ message: String) { errorDescription = message }
}

@available(macOS 26.0, *)
func transcribe(_ file: URL) async throws -> String {
    let locales = await SpeechTranscriber.installedLocales
    guard
        let locale = locales.first(where: { $0.identifier == "fr_CA" })
            ?? locales.first(where: { $0.language.languageCode?.identifier == "fr" })
    else {
        throw SpeechIssue("Install French speech recognition in macOS settings or use --text.")
    }
    let transcriber = SpeechTranscriber(locale: locale, preset: .transcription)
    let analyzer = SpeechAnalyzer(modules: [transcriber])
    let audio = try AVAudioFile(forReading: file)
    try await analyzer.start(inputAudioFile: audio, finishAfterFile: true)
    var parts: [String] = []
    for try await result in transcriber.results where result.isFinal {
        parts.append(String(result.text.characters))
    }
    return parts.joined(separator: " ")
}

@main struct SpeechInput {
    static func main() async {
        do {
            guard #available(macOS 26.0, *) else { throw SpeechIssue("Use --text on macOS before 26.") }
            let input: URL
            let recorded = CommandLine.arguments.count == 1
            if recorded {
                input = URL(fileURLWithPath: CommandLine.arguments[0]).deletingLastPathComponent()
                    .appendingPathComponent(
                        UUID().uuidString + ".caf")
            } else {
                input = URL(fileURLWithPath: CommandLine.arguments[1])
            }
            defer { if recorded { try? FileManager.default.removeItem(at: input) } }
            if recorded {
                guard await AVCaptureDevice.requestAccess(for: .audio) else {
                    throw SpeechIssue("Microphone permission denied.")
                }
                let recorder = try AVAudioRecorder(
                    url: input,
                    settings: [
                        AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: 16000,
                        AVNumberOfChannelsKey: 1, AVLinearPCMBitDepthKey: 16,
                    ])
                guard recorder.record(forDuration: 10) else { throw SpeechIssue("Recording failed.") }
                FileHandle.standardError.write(Data("Parle maintenant (10 secondes)…\n".utf8))
                try await Task.sleep(for: .seconds(10))
                recorder.stop()
            }
            print(try await transcribe(input))
        } catch {
            FileHandle.standardError.write(Data((error.localizedDescription + "\n").utf8))
            exit(1)
        }
    }
}
