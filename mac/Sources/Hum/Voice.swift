import AVFoundation
import Speech

/// Hold-to-talk transcription, on device when the Mac supports it.
@MainActor
final class Voice {
    enum Failure: Error { case denied, unavailable }

    /// Live transcript while listening.
    var onPartial: ((String) -> Void)?

    private let engine = AVAudioEngine()
    private var request: SFSpeechAudioBufferRecognitionRequest?
    private var task: SFSpeechRecognitionTask?
    private var text = ""
    private var finish: ((String) -> Void)?
    private let recognizer = SFSpeechRecognizer()

    var isListening: Bool { request != nil }

    static func authorize() async -> Bool {
        let speech = await withCheckedContinuation { c in
            SFSpeechRecognizer.requestAuthorization { c.resume(returning: $0 == .authorized) }
        }
        guard speech else { return false }
        return await AVCaptureDevice.requestAccess(for: .audio)
    }

    func start() throws {
        guard let recognizer, recognizer.isAvailable else { throw Failure.unavailable }
        cancel()
        text = ""
        let req = SFSpeechAudioBufferRecognitionRequest()
        req.shouldReportPartialResults = true
        if recognizer.supportsOnDeviceRecognition { req.requiresOnDeviceRecognition = true }
        req.addsPunctuation = false
        request = req
        let input = engine.inputNode
        let format = input.outputFormat(forBus: 0)
        input.installTap(onBus: 0, bufferSize: 1024, format: format) { buffer, _ in req.append(buffer) }
        engine.prepare()
        try engine.start()
        task = recognizer.recognitionTask(with: req) { [weak self] result, error in
            let partial = result?.bestTranscription.formattedString
            let final = result?.isFinal ?? false
            let failed = error != nil
            DispatchQueue.main.async {
                guard let self else { return }
                if let partial { self.text = partial; self.onPartial?(partial) }
                if final || failed { self.done() }
            }
        }
    }

    /// Stops listening; `completion` gets the final transcript (possibly empty).
    func stop(_ completion: @escaping (String) -> Void) {
        guard request != nil else { completion(""); return }
        finish = completion
        engine.stop()
        engine.inputNode.removeTap(onBus: 0)
        request?.endAudio()
        // The final result normally arrives within a few hundred ms; don't wait forever.
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) { [weak self] in self?.done() }
    }

    func cancel() {
        finish = nil
        if engine.isRunning {
            engine.stop()
            engine.inputNode.removeTap(onBus: 0)
        }
        task?.cancel()
        task = nil
        request = nil
    }

    private func done() {
        guard let f = finish else { return }
        finish = nil
        task?.cancel()
        task = nil
        request = nil
        f(text.trimmingCharacters(in: .whitespacesAndNewlines))
    }
}
