import CovalentVoice
import Testing

struct VoiceSessionStatusTests {
    @Test("startup and an interrupted or ended session allow normal Auto-Lock", arguments: [
        VoiceSessionStatus.off, .starting, .paused,
    ])
    func inactiveSession(_ status: VoiceSessionStatus) {
        #expect(!status.keepsScreenAwake(sceneIsActive: true))
    }

    @Test("every phase of an established session holds the screen awake only in the active scene", arguments: [
        VoiceSessionStatus.listening, .transcribing, .thinking, .speaking,
    ])
    func establishedSession(_ status: VoiceSessionStatus) {
        #expect(status.keepsScreenAwake(sceneIsActive: true))
        #expect(!status.keepsScreenAwake(sceneIsActive: false))
    }
}
