import AVFoundation
import CovalentVoice
import Observation

/// VoiceSession is voice mode's microphone, speaker and server, wired to the turn-taking rules
/// in VoiceLoop. It listens with echo cancellation and reads each reply aloud as it is written,
/// until stopped. Because the app records and plays audio, iOS keeps it running with the phone
/// locked or another app in front.
@MainActor @Observable
final class VoiceSession {
    enum Status {
        case off, starting, listening, transcribing, thinking, speaking, paused
    }

    private(set) var status = Status.off {
        didSet {
            // A reply's echo can be as loud in the microphone as the user, so loudness cannot
            // tell them apart. While a reply plays the microphone is muted, and iOS, which
            // cancels the echo, says when the user speaks over it.
            guard audioOpened, (status == .speaking) != (oldValue == .speaking) else { return }
            engine.inputNode.isVoiceProcessingInputMuted = status == .speaking
        }
    }
    /// error is what went wrong in the last turn. The next turn clears it.
    private(set) var error: String?
    /// level is the microphone's loudness in decibels, for the meter.
    private(set) var level: Float = -100
    /// muted stops the listening; a reply still plays.
    private(set) var muted = false

    private let engine = AVAudioEngine()
    private let player = AVAudioPlayerNode()
    private var detector = SpeechDetector(rate: 16000)
    private var loop: VoiceLoop?
    private var listen: Listen?
    private var observers: [NSObjectProtocol] = []
    private var startup: Task<Void, Never>?
    private var review: VoiceReview?
    private var reviewWatcher: Task<Void, Never>?
    private var audioOpened = false
    /// starts counts starts and stops, so a start overtaken by either gives up.
    private var starts = 0
    /// ended is told each time voice mode ends, with the reason when something failed.
    var ended: (String?) -> Void = { _ in }

    // Formats never change; the audio thread reads them too.
    nonisolated private static let heard = AVAudioFormat(
        commonFormat: .pcmFormatFloat32, sampleRate: 16000, channels: 1, interleaved: false)!
    nonisolated private static let said = AVAudioFormat(
        commonFormat: .pcmFormatFloat32, sampleRate: Server.speechRate, channels: 1,
        interleaved: false)!

    /// Reserve the start synchronously: a newer bridge message can stop it even while WebKit
    /// is retrieving cookies for the native requests.
    func start(server: Server, chatId: String, cookies: @escaping @MainActor () async -> [HTTPCookie]) {
        close()
        let start = starts
        status = .starting
        startup = Task { [weak self] in
            let cookies = await cookies()
            guard let self, self.starts == start else { return }
            let host = server.base.host()?.lowercased()
            for cookie in cookies where cookie.domain == host {
                HTTPCookieStorage.shared.setCookie(cookie)
            }
            await openVoice(server: server, chatId: chatId, start: start)
        }
    }

    private func openVoice(server: Server, chatId: String, start: Int) async {
        let review = VoiceReview(
            status: { try await server.mcpConsentStatus(chatId: chatId) },
            onEnd: { [weak self] reason in
                guard let self, self.starts == start else { return }
                if let reason { fail(reason) } else { stop() }
            })
        self.review = review
        guard await review.allowsVoice() else { return }
        let allowed = await AVAudioApplication.requestRecordPermission()
        guard start == starts else { return }
        guard allowed else {
            return fail("Covalent can't use the microphone. Allow it in Settings.")
        }
        do {
            let available = try await server.voice()
            guard start == starts else { return }
            guard available else {
                return fail("Covalent's voice is off: start it with OPENAI_API_KEY set.")
            }
            // Permission prompts and the availability check can outlast an earlier clear status.
            guard await review.allowsVoice(), start == starts else { return }
            audioOpened = true
            try open()
            let listen = Listen(url: server.listen)
            self.listen = listen
            loop = VoiceLoop(
                .init(
                    transcribe: { [weak self] audio in
                        // The words streamed while speaking come sooner; a turn that could not
                        // be streamed is sent whole, unless voice stopped in the meantime.
                        if let words = try? await listen.commit() { return words }
                        guard !review.isClosed, let self, status != .paused else { throw CancellationError() }
                        return try await server.transcribe(wav: wav(audio, rate: 16000))
                    },
                    send: { text in
                        do { return try await server.send(chatId: chatId, text: text) }
                        catch {
                            review.handleRefusal(error)
                            throw error
                        }
                    },
                    speak: { [unowned self] in speak(server.speech($0), onAudio: $1) },
                    // A reply that can't be asked about is treated as finished.
                    pending: { (try? await server.pending($0)) ?? false },
                    allowsVoice: { await review.allowsVoice() },
                    cancel: { reply in try? await server.cancel(chatId: reply.chatId) },
                    onStatus: { [unowned self] in show($0) },
                    onError: { [unowned self] error in
                        if !review.handleRefusal(error) { self.error = error.localizedDescription }
                    }
                ))
            status = .listening
            reviewWatcher = Task { await review.watch() }
        } catch {
            guard start == starts else { return }
            fail(error.localizedDescription)
        }
    }

    /// Stop ends voice mode; a reply still being written finishes as text.
    func stop() {
        guard status != .off else { return }
        close()
        ended(nil)
    }

    private func fail(_ message: String) {
        close()
        ended(message)
    }

    /// Close lets go of the microphone, the speaker and the turn in hand.
    func close() {
        starts += 1
        startup?.cancel()
        startup = nil
        review?.close()
        review = nil
        reviewWatcher?.cancel()
        reviewWatcher = nil
        loop?.close()
        loop = nil
        listen?.close()
        listen = nil
        if audioOpened {
            if status == .speaking { engine.inputNode.isVoiceProcessingInputMuted = false }
            player.stop()
            engine.inputNode.removeTap(onBus: 0)
            engine.stop()
            observers.forEach(NotificationCenter.default.removeObserver)
            observers = []
            try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
            audioOpened = false
        }
        detector = SpeechDetector(rate: 16000)
        level = -100
        muted = false
        error = nil
        status = .off
    }

    /// Interrupt stops the reply being waited for or read aloud.
    func interrupt() {
        loop?.interrupt()
    }

    func toggleMute() {
        muted.toggle()
        // What was heard before the mute is not part of what is said after it.
        listen?.discard()
        detector = SpeechDetector(rate: 16000)
        level = -100
    }

    /// Open sets up the audio session and engine: voice chat mode on the loudspeaker, with the
    /// system's echo cancellation so the reply is not heard as the user speaking.
    private func open() throws {
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(
            .playAndRecord, mode: .voiceChat, options: [.defaultToSpeaker, .allowBluetoothHFP])
        try session.setActive(true)
        try engine.inputNode.setVoiceProcessingEnabled(true)
        let start = starts
        _ = engine.inputNode.setMutedSpeechActivityEventListener { [weak self] event in
            guard event == .started else { return }
            Task { @MainActor in
                guard let self, self.starts == start else { return }
                self.spokeOver()
            }
        }
        if player.engine == nil { engine.attach(player) }
        engine.connect(player, to: engine.mainMixerNode, format: Self.said)
        try run()
        let center = NotificationCenter.default
        observers = [
            center.addObserver(
                forName: AVAudioSession.interruptionNotification, object: session, queue: .main
            ) { [weak self] note in
                let began = (note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt)
                    == AVAudioSession.InterruptionType.began.rawValue
                Task { @MainActor in
                    guard let self, self.starts == start else { return }
                    self.interrupted(began: began)
                }
            },
            // The engine stops itself when the audio route or format changes, such as when
            // AirPods connect, and stays stopped until started again.
            center.addObserver(
                forName: .AVAudioEngineConfigurationChange, object: engine, queue: .main
            ) { [weak self] _ in
                Task { @MainActor in
                    guard let self, self.starts == start else { return }
                    self.reconfigured()
                }
            },
        ]
    }

    /// Run taps the microphone in its current format and starts the engine and player.
    private func run() throws {
        let input = engine.inputNode
        input.removeTap(onBus: 0)
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0, let converter = AVAudioConverter(from: format, to: Self.heard)
        else {
            throw Server.Failure(message: "The microphone's format can't be converted.")
        }
        converter.downmix = true
        let start = starts
        input.installTap(onBus: 0, bufferSize: 1024, format: format) { [weak self] buffer, _ in
            let frame = Self.convert(buffer, with: converter)
            Task { @MainActor in
                guard let self, self.starts == start else { return }
                self.hear(frame)
            }
        }
        engine.prepare()
        try engine.start()
        // A player left playing while the engine restarts keeps counting time but plays nothing
        // it is given afterwards. Stopping it first starts it afresh.
        player.stop()
        player.play()
    }

    /// Reconfigured restarts the engine after the system stopped it for a route change.
    private func reconfigured() {
        guard audioOpened, status != .paused else { return }
        do {
            try run()
        } catch {
            fail("Voice mode stopped: \(error.localizedDescription)")
        }
    }

    /// Convert turns one microphone buffer into 16 kHz mono samples, on the audio thread.
    private nonisolated static func convert(_ buffer: AVAudioPCMBuffer, with converter: AVAudioConverter)
        -> [Float]
    {
        let ratio = heard.sampleRate / buffer.format.sampleRate
        let capacity = AVAudioFrameCount(Double(buffer.frameLength) * ratio) + 32
        guard let out = AVAudioPCMBuffer(pcmFormat: heard, frameCapacity: capacity) else { return [] }
        var given = false
        converter.convert(to: out, error: nil) { _, status in
            if given {
                status.pointee = .noDataNow
                return nil
            }
            given = true
            status.pointee = .haveData
            return buffer
        }
        guard let samples = out.floatChannelData?[0] else { return [] }
        return Array(UnsafeBufferPointer(start: samples, count: Int(out.frameLength)))
    }

    private func hear(_ frame: [Float]) {
        guard let loop, status != .paused, !muted, !frame.isEmpty else { return }
        level = SpeechDetector.level(frame)
        // While a turn is being streamed, each frame goes to Covalent as it is heard. The frame
        // that starts a turn goes with the rest of what the detector heard of it.
        listen?.frame(frame)
        for event in detector.feed(frame) {
            switch event {
            case .started:
                loop.speechStarted()
                listen?.start(detector.utterance)
            case .ended(let utterance):
                Task { [weak self] in
                    guard let self, self.loop === loop, status != .paused else { return }
                    await loop.heard(utterance)
                }
            }
        }
    }

    /// SpokeOver is iOS hearing the user while a reply plays, which stops the reply. What the
    /// user said before the microphone came back is not heard.
    private func spokeOver() {
        guard status == .speaking, !muted else { return }
        loop?.speechStarted()
    }

    private func show(_ status: VoiceStatus) {
        if status == .transcribing { error = nil }
        switch status {
        case .listening: self.status = .listening
        case .transcribing: self.status = .transcribing
        case .thinking: self.status = .thinking
        case .speaking: self.status = .speaking
        }
    }

    /// Speak plays a reply's speech as it arrives. Its done returns once the last of it is heard.
    private func speak(
        _ stream: AsyncThrowingStream<[Float], Error>, onAudio: @escaping @MainActor () -> Void
    ) -> Speech {
        let player = self.player
        let task = Task {
            var started = false
            for try await samples in stream {
                try Task.checkCancellation()
                guard let buffer = AVAudioPCMBuffer(
                    pcmFormat: Self.said, frameCapacity: AVAudioFrameCount(samples.count))
                else { continue }
                buffer.frameLength = AVAudioFrameCount(samples.count)
                samples.withUnsafeBufferPointer {
                    buffer.floatChannelData![0].update(from: $0.baseAddress!, count: samples.count)
                }
                // Queued without waiting: the stream keeps arriving while this plays.
                player.scheduleBuffer(buffer, completionHandler: nil)
                if !started { onAudio() }
                started = true
            }
            try Task.checkCancellation()
            // A last, silent buffer reports when everything before it has been played.
            guard let end = AVAudioPCMBuffer(pcmFormat: Self.said, frameCapacity: 240) else { return }
            end.frameLength = 240
            _ = await player.scheduleBuffer(end, completionCallbackType: .dataPlayedBack)
        }
        return Speech(
            stop: {
                task.cancel()
                player.stop()
                player.play()
            },
            done: { try await task.value })
    }

    /// Interrupted pauses voice mode for a call or Siri and resumes it afterwards.
    private func interrupted(began: Bool) {
        guard audioOpened else { return }
        guard began else { return resume() }
        loop?.pause()
        listen?.discard()
        detector = SpeechDetector(rate: 16000)
        status = .paused
    }

    /// Resume takes the microphone back after a pause. iOS does not always say when a pause
    /// is over, so the bar offers it too.
    func resume() {
        guard status == .paused, let review else { return }
        let start = starts
        Task { [weak self] in
            guard await review.allowsVoice(), let self, start == starts, status == .paused else { return }
            do {
                try AVAudioSession.sharedInstance().setActive(true)
                try run()
                status = .listening
            } catch {
                fail("Voice mode could not resume: \(error.localizedDescription)")
            }
        }
    }
}
