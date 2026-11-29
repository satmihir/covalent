import CovalentVoice
import Foundation
import Testing

/// Frames builds 50 ms frames at 16 kHz: a sine at the given loudness, or silence-level noise.
private func frames(_ count: Int, decibels: Float) -> [[Float]] {
    let amplitude = pow(10, decibels / 20) * Float(2).squareRoot()
    return (0..<count).map { frame in
        (0..<800).map { i in amplitude * sin(Float(frame * 800 + i) * 0.2) }
    }
}

private func run(_ detector: inout SpeechDetector, _ frames: [[Float]]) -> [SpeechDetector.Event] {
    frames.flatMap { detector.feed($0) }
}

@Test func speechAboveTheRoomStartsAnUtteranceAndAPauseEndsIt() {
    var detector = SpeechDetector(rate: 16000)
    #expect(run(&detector, frames(20, decibels: -60)).isEmpty)
    let started = run(&detector, frames(4, decibels: -60) + frames(6, decibels: -20))
    #expect(started == [.started])
    // What was heard so far is there to be streamed: the half second kept up to the frame
    // that confirmed the speech, and the one frame since.
    #expect(detector.utterance.count == Int(16000 * 0.55))
    // A short breath does not end it; 800 ms of quiet does.
    #expect(run(&detector, frames(6, decibels: -60) + frames(4, decibels: -20)).isEmpty)
    let ended = run(&detector, frames(16, decibels: -60))
    guard case .ended(let utterance) = ended.first, ended.count == 1 else {
        Issue.record("expected one utterance, got \(ended)")
        return
    }
    // The half second held while speech was confirmed, then the last loud frame, the breath,
    // more speech and the closing pause: 0.5 + 0.05 + 0.3 + 0.2 + 0.8 seconds.
    #expect(utterance.count == Int(16000 * 1.85))
}

@Test func aClickTooShortForSpeechStartsNothing() {
    var detector = SpeechDetector(rate: 16000)
    let events = run(&detector, frames(10, decibels: -60) + frames(2, decibels: -15) + frames(20, decibels: -60))
    #expect(events.isEmpty)
}

@Test func aSteadilyNoisyRoomRaisesTheBarForSpeech() {
    var detector = SpeechDetector(rate: 16000)
    // A fan at -38 dB, from the first frame on, is never speech.
    #expect(run(&detector, frames(100, decibels: -38)).isEmpty)
    // Talking over it is.
    #expect(run(&detector, frames(8, decibels: -15)) == [.started])
}

/// Ended returns the utterances among events.
private func ended(_ events: [SpeechDetector.Event]) -> [[Float]] {
    events.compactMap { if case .ended(let utterance) = $0 { utterance } else { nil } }
}

/// Names says which events happened, so a failure does not print minutes of samples.
private func names(_ events: [SpeechDetector.Event]) -> [String] {
    events.map { if case .started = $0 { "started" } else { "ended" } }
}

@Test func talkingWithBreathsPastThirtySecondsIsOneUtterance() {
    var detector = SpeechDetector(rate: 16000)
    let loud = frames(1, decibels: -20)[0]
    let quiet = frames(1, decibels: -60)[0]
    _ = run(&detector, Array(repeating: quiet, count: 20))
    // 44.7 seconds of talking, past the old 30 s cutoff: 4.7 s of speech and a 0.3 s breath,
    // nine times over, without the last breath.
    let cycle = Array(repeating: loud, count: 94) + Array(repeating: quiet, count: 6)
    let talking = Array(Array(repeating: cycle, count: 9).joined().dropLast(6))
    #expect(names(run(&detector, talking)) == ["started"])
    let utterances = ended(run(&detector, Array(repeating: quiet, count: 16)))
    #expect(utterances.count == 1)
    // The half second held when the fifth loud frame confirmed speech, everything after that
    // frame, and the closing pause: 10 + (894 - 5) + 16 frames of 50 ms.
    let samples = (10 + 889 + 16) * 800
    #expect(utterances.first?.count == samples)
}

@Test func anUtteranceThatNeverPausesEndsAtFiveMinutes() {
    var detector = SpeechDetector(rate: 16000)
    #expect(detector.longest == 300)
    let loud = frames(1, decibels: -20)[0]
    _ = run(&detector, frames(20, decibels: -60))
    // Speech is confirmed on the fifth loud frame with half a second in hand, so the
    // utterance reaches 300 s, 6000 frames, on loud frame 5 + 5990.
    #expect(names(run(&detector, Array(repeating: loud, count: 5994))) == ["started"])
    let utterances = ended(run(&detector, [loud]))
    #expect(utterances.count == 1)
    #expect(utterances.first?.count == 300 * 16000)
}

@Test func anUtteranceThatNeverPausesEndsAtTheLongestLength() {
    var detector = SpeechDetector(rate: 16000)
    detector.longest = 2
    let events = run(&detector, frames(10, decibels: -60) + frames(60, decibels: -20))
    #expect(events.first == .started)
    #expect(events.filter { if case .ended = $0 { true } else { false } }.count == 1)
}
