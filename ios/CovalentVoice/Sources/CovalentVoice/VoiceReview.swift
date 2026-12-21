import Foundation

/// VoiceReview guards one native voice session. Once review is observed, no late status response
/// can reopen voice; the user can start a new session after reviewing the call in chat.
@MainActor
public final class VoiceReview {
    private let status: @MainActor () async throws -> Server.MCPConsentStatus?
    private let onEnd: @MainActor (_ message: String?) -> Void
    private var hasStatusRoute = false
    public private(set) var isClosed = false

    public init(
        status: @escaping @MainActor () async throws -> Server.MCPConsentStatus?,
        onEnd: @escaping @MainActor (String?) -> Void
    ) {
        self.status = status
        self.onEnd = onEnd
    }

    /// Check just before opening audio, sending a turn, or cancelling a reply from voice.
    public func allowsVoice() async -> Bool {
        guard !isClosed, !Task.isCancelled else { return false }
        do {
            let review = try await status()
            guard !isClosed, !Task.isCancelled else { return false }
            if let review {
                hasStatusRoute = true
                if review.pending { end(nil) }
            } else if hasStatusRoute {
                // Only a server that hasn't previously answered the route gets legacy fallback.
                end("Covalent no longer reports MCP review status.")
            }
        } catch {
            guard !isClosed, !Task.isCancelled else { return false }
            end(error.localizedDescription)
        }
        return !isClosed
    }

    /// Watch independently of the WebView, which may be suspended while audio is active.
    public func watch() async {
        while !isClosed {
            do { try await Task.sleep(for: .seconds(1)) } catch { return }
            guard await allowsVoice() else { return }
        }
    }

    /// A spoken send or speech request can lose a race to review starting on the server.
    @discardableResult
    public func handleRefusal(_ error: Error) -> Bool {
        guard (error as? Server.Failure)?.code == Server.mcpConsentPending else { return false }
        end(nil)
        return true
    }

    public func close() {
        isClosed = true
    }

    private func end(_ message: String?) {
        guard !isClosed else { return }
        close()
        onEnd(message)
    }
}
