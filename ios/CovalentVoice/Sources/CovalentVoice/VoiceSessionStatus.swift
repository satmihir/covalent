/// Status of native voice mode, including startup and interruptions outside the turn-taking loop.
public enum VoiceSessionStatus {
    case off, starting, listening, transcribing, thinking, speaking, paused

    public func keepsScreenAwake(sceneIsActive: Bool) -> Bool {
        guard sceneIsActive else { return false }
        switch self {
        case .off, .starting, .paused: return false
        case .listening, .transcribing, .thinking, .speaking: return true
        }
    }
}
