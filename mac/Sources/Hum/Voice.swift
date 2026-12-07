import AVFoundation
import Speech

/// Dictation into the command bar: `start()` listens and streams the transcript to
/// `onPartial`; `stop()` keeps what was heard. On device when the Mac supports it.
/// Every step is logged to ~/Library/Logs/hum-app.log, since failures here are otherwise silent.
@MainActor
final class Voice {
    enum Failure: Error, CustomStringConvertible {
        case denied(String), unavailable(String)
        var description: String {
            switch self {
            case .denied(let s), .unavailable(let s): s
            }
        }
    }

    /// Live transcript while listening.
    var onPartial: ((String) -> Void)?
    /// Listening ended on its own: the recogniser finished, or failed (with the error).
    var onEnded: ((Error?) -> Void)?

    /// One engine per dictation, released when it ends: an engine whose input node has been
    /// touched keeps the input device open (the mic indicator, AirPods in call mode).
    private var engine: AVAudioEngine?
    private var request: SFSpeechAudioBufferRecognitionRequest?
    private var task: SFSpeechRecognitionTask?
    private let meter = Meter()

    var isListening: Bool { request != nil }

    /// Speech recognition, then the microphone. Nil when both are allowed, else what's missing.
    static func authorize() async -> String? {
        let speech = await withCheckedContinuation { c in
            SFSpeechRecognizer.requestAuthorization { c.resume(returning: $0) }
        }
        debugLog("voice: speech authorization \(speech.rawValue)")
        guard speech == .authorized else { return "Speech Recognition" }
        let mic = await AVCaptureDevice.requestAccess(for: .audio)
        debugLog("voice: microphone \(mic)")
        return mic ? nil : "Microphone"
    }

    /// The recogniser for the user's language, else US English (some regional variants have
    /// no recogniser, or none available right now).
    private static func recognizer() -> SFSpeechRecognizer? {
        for locale in [Locale.current, Locale(identifier: "en-US")] {
            guard let r = SFSpeechRecognizer(locale: locale) else {
                debugLog("voice: no recogniser for \(locale.identifier)")
                continue
            }
            debugLog("voice: recogniser \(locale.identifier) available \(r.isAvailable) on-device \(r.supportsOnDeviceRecognition)")
            if r.isAvailable { return r }
        }
        return nil
    }

    func start() throws {
        cancel()
        guard let recognizer = Self.recognizer() else { throw Failure.unavailable("No speech recogniser available") }
        let req = SFSpeechAudioBufferRecognitionRequest()
        req.shouldReportPartialResults = true
        if recognizer.supportsOnDeviceRecognition { req.requiresOnDeviceRecognition = true }
        req.addsPunctuation = false
        request = req
        let engine = AVAudioEngine()
        self.engine = engine
        let format = engine.inputNode.outputFormat(forBus: 0)
        debugLog("voice: input \(format.sampleRate) Hz, \(format.channelCount) ch")
        guard format.sampleRate > 0, format.channelCount > 0 else {
            request = nil
            self.engine = nil
            throw Failure.unavailable("No microphone input")
        }
        meter.reset()
        Self.tap(engine.inputNode, format: format, into: req, meter: meter)
        engine.prepare()
        do {
            try engine.start()
        } catch {
            engine.inputNode.removeTap(onBus: 0)
            request = nil
            self.engine = nil
            throw Failure.unavailable("Audio engine: \(error.localizedDescription)")
        }
        task = Self.recognize(recognizer, req) { [weak self] partial, ended, error in
            guard let self, self.request === req else { return }
            if let partial { self.onPartial?(partial) }
            if ended {
                if let error { debugLog("voice: recogniser ended with \(Self.describe(error))") }
                self.teardown()
                self.onEnded?(error)
            }
        }
        // One look at the input after a second: silence here means the wrong input device.
        DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self, meter] in
            guard let self, self.request === req else { return }
            let (buffers, peak) = meter.read()
            debugLog("voice: after 1 s, \(buffers) buffers, peak \(String(format: "%.4f", peak))")
        }
    }

    /// Stops listening and keeps the transcript where it is.
    func stop() {
        guard isListening else { return }
        debugLog("voice: stopped")
        teardown()
    }

    func cancel() {
        guard isListening || engine != nil else { return }
        teardown()
    }

    private func teardown() {
        if let engine {
            if engine.isRunning { engine.stop() }
            engine.inputNode.removeTap(onBus: 0)
            engine.reset()
        }
        engine = nil
        request?.endAudio()
        task?.cancel()
        task = nil
        request = nil
    }

    static func describe(_ error: Error) -> String {
        let e = error as NSError
        return "\(e.domain) \(e.code): \(e.localizedDescription)"
    }

    // The audio tap and the recogniser call back on their own threads, so these closures are
    // built outside the main actor.
    nonisolated private static func tap(_ input: AVAudioInputNode, format: AVAudioFormat,
                                        into req: SFSpeechAudioBufferRecognitionRequest, meter: Meter) {
        input.installTap(onBus: 0, bufferSize: 1024, format: format) { buffer, _ in
            req.append(buffer)
            meter.add(buffer)
        }
    }

    nonisolated private static func recognize(_ r: SFSpeechRecognizer, _ req: SFSpeechAudioBufferRecognitionRequest,
                                              update: @escaping @MainActor (String?, Bool, Error?) -> Void) -> SFSpeechRecognitionTask {
        r.recognitionTask(with: req) { result, error in
            let partial = result?.bestTranscription.formattedString
            let ended = (result?.isFinal ?? false) || error != nil
            DispatchQueue.main.async { update(partial, ended, error) }
        }
    }
}

/// Counts buffers and the loudest sample, from the audio thread.
final class Meter: @unchecked Sendable {
    private let lock = NSLock()
    private var buffers = 0
    private var peak: Float = 0

    func reset() { lock.withLock { buffers = 0; peak = 0 } }

    func add(_ b: AVAudioPCMBuffer) {
        var p: Float = 0
        if let ch = b.floatChannelData {
            for i in 0..<Int(b.frameLength) { p = max(p, abs(ch[0][i])) }
        }
        lock.withLock { buffers += 1; peak = max(peak, p) }
    }

    func read() -> (Int, Float) { lock.withLock { (buffers, peak) } }
}
