import Foundation

/// Server calls the Covalent routes voice mode uses, the same ones the page's voice mode does.
public struct Server: Sendable {
    /// Reply names a spoken message's reply, which is read aloud as it is written.
    public struct Reply: Equatable, Sendable {
        public let chatId: String
        public let replyId: String

        public init(chatId: String, replyId: String) {
            self.chatId = chatId
            self.replyId = replyId
        }
    }

    /// Failure is a refused request, in the words Covalent gave. Its code is Covalent's name
    /// for the refusal, such as "unauthorized" from one that wants its access token.
    public struct Failure: LocalizedError {
        public let message: String
        public let code: String?
        public var errorDescription: String? { message }

        public init(message: String, code: String? = nil) {
            self.message = message
            self.code = code
        }
    }

    /// MCP review status contains no review contents or action credentials.
    public struct MCPConsentStatus: Decodable, Equatable, Sendable {
        public let enabled: Bool
        public let pending: Bool
    }

    public static let mcpConsentPending = "mcp_consent_pending"

    public let base: URL

    public init(base: URL) {
        self.base = base
    }

    /// Init takes an address as typed. A bare name is taken to be HTTPS; nil means it is not
    /// an HTTP address at all.
    public init?(address: String) {
        let typed = address.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !typed.isEmpty,
            let url = URL(string: typed.contains("://") ? typed : "https://" + typed),
            url.scheme == "https" || url.scheme == "http", url.host() != nil
        else { return nil }
        base = url
    }

    /// Voice reports whether Covalent can transcribe and speak, which needs its OpenAI key.
    /// It fails when the address answers but is not Covalent.
    public func voice() async throws -> Bool {
        let body = try await json("GET", "api/voice")
        guard let available = body["available"] as? Bool else {
            throw Failure(message: "That address answered, but not as Covalent.")
        }
        return available
    }

    /// A separate, uncached session shares the web sign-in and bounds even a stalled response.
    private static let consentSession: URLSession = {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpCookieStorage = .shared
        configuration.urlCache = nil
        configuration.timeoutIntervalForRequest = 2
        configuration.timeoutIntervalForResource = 3
        return URLSession(configuration: configuration)
    }()

    /// Status is nil only when an older server does not have the route.
    public func mcpConsentStatus(chatId: String) async throws -> MCPConsentStatus? {
        let (data, response) = try await Self.consentSession.data(for: mcpConsentRequest(chatId: chatId))
        guard let response = response as? HTTPURLResponse else {
            throw Failure(message: "Covalent did not return MCP review status.")
        }
        return try Self.decodeMCPConsentStatus(data, response: response)
    }

    func mcpConsentRequest(chatId: String) -> URLRequest {
        var request = request("GET", "api/chats/\(chatId)/mcp-consent/status")
        request.cachePolicy = .reloadIgnoringLocalCacheData
        request.setValue("no-cache, no-store", forHTTPHeaderField: "Cache-Control")
        return request
    }

    static func decodeMCPConsentStatus(_ data: Data, response: HTTPURLResponse) throws -> MCPConsentStatus? {
        // Older Covalent versions send unknown routes to the web app's index. Some serve a
        // bare 404 instead. A JSON 404 (e.g. a missing chat) is not a compatibility signal.
        let status = response.statusCode
        if status == 404, data.isEmpty { return nil }
        if status == 200 || status == 404, response.mimeType == "text/html",
            let html = String(data: data, encoding: .utf8),
            html.contains("<title>Covalent</title>"), html.contains("<div id=\"root\"></div>")
        { return nil }
        guard status == 200, let value = try? JSONDecoder().decode(MCPConsentStatus.self, from: data) else {
            throw Failure(message: "Covalent did not return MCP review status.")
        }
        return value
    }

    /// Transcribe turns a recorded utterance into text.
    public func transcribe(wav: Data) async throws -> String {
        let body = try await json("POST", "api/transcribe", body: wav, type: "audio/wav")
        return body["text"] as? String ?? ""
    }

    /// Send posts a spoken message and returns its reply, which is still being written.
    public func send(chatId: String, text: String) async throws -> Reply {
        let requestId = UUID().uuidString
        let message: [String: Any] = ["request_id": requestId, "text": text, "spoken": true]
        let body = try await json(
            "POST", "api/chats/\(chatId)/messages",
            body: try JSONSerialization.data(withJSONObject: message))
        return try Self.pairedReply(body, chatId: chatId, requestId: requestId)
    }

    /// The server stores the user and reply together. Later rows may be notices or other turns.
    static func pairedReply(_ body: [String: Any], chatId: String, requestId: String) throws -> Reply {
        guard let messages = body["messages"] as? [[String: Any]],
            let index = messages.firstIndex(where: {
                $0["id"] as? String == requestId && $0["role"] as? String == "user"
                    && $0["chat_id"] as? String == chatId
            }), index + 1 < messages.count,
            messages[index + 1]["role"] as? String == "assistant",
            messages[index + 1]["chat_id"] as? String == chatId,
            let id = messages[index + 1]["id"] as? String
        else {
            throw Failure(message: "Covalent did not return the reply.")
        }
        return Reply(chatId: chatId, replyId: id)
    }

    /// Speech streams a reply read aloud: 16-bit mono samples at `speechRate`, in chunks as
    /// they arrive. The stream ends when the reading ends; cancelling it stops the reading.
    public func speech(_ reply: Reply) -> AsyncThrowingStream<[Float], Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    let path = "api/chats/\(reply.chatId)/messages/\(reply.replyId)/speech"
                    let (bytes, response) = try await URLSession.shared.bytes(
                        for: request("GET", path))
                    try await refused(response, bytes: bytes)
                    var decoder = Pcm16Decoder()
                    var chunk: [UInt8] = []
                    // 50 ms of speech per chunk keeps the first words quick and the scheduling light.
                    chunk.reserveCapacity(2400)
                    for try await byte in bytes {
                        chunk.append(byte)
                        if chunk.count >= 2400 {
                            continuation.yield(decoder.decode(chunk))
                            chunk.removeAll(keepingCapacity: true)
                        }
                    }
                    let rest = decoder.decode(chunk)
                    if !rest.isEmpty { continuation.yield(rest) }
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: error)
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    /// Pending reports whether a reply is still being written.
    public func pending(_ reply: Reply) async throws -> Bool {
        let body = try await json("GET", "api/chats/\(reply.chatId)")
        let messages = body["messages"] as? [[String: Any]] ?? []
        return messages.contains {
            $0["id"] as? String == reply.replyId && $0["status"] as? String == "pending"
        }
    }

    /// listen is the WebSocket address that takes voice mode's speech while it is spoken.
    public var listen: URL {
        var parts = URLComponents(url: base.appending(path: "api/listen"), resolvingAgainstBaseURL: false)!
        parts.scheme = base.scheme == "http" ? "ws" : "wss"
        return parts.url!
    }

    /// Cancel stops the chat's reply that is still being written.
    public func cancel(chatId: String) async throws {
        _ = try await json("POST", "api/chats/\(chatId)/cancel")
    }

    /// speechRate is the sample rate of the speech stream.
    public static let speechRate = 24000.0

    private func request(_ method: String, _ path: String, body: Data? = nil, type: String? = nil)
        -> URLRequest
    {
        var request = URLRequest(url: base.appending(path: path))
        request.httpMethod = method
        request.httpBody = body
        if let type = type ?? (body == nil ? nil : "application/json") {
            request.setValue(type, forHTTPHeaderField: "Content-Type")
        }
        return request
    }

    private func json(_ method: String, _ path: String, body: Data? = nil, type: String? = nil)
        async throws -> [String: Any]
    {
        let (data, response) = try await URLSession.shared.data(
            for: request(method, path, body: body, type: type))
        let object = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] ?? [:]
        if let status = (response as? HTTPURLResponse)?.statusCode, !(200..<300).contains(status) {
            throw Failure(
                message: object["message"] as? String ?? "Covalent answered \(status).",
                code: object["error"] as? String)
        }
        return object
    }

    /// Refused turns a failed speech request into its message; a good one is left to stream.
    private func refused(_ response: URLResponse, bytes: URLSession.AsyncBytes) async throws {
        guard let status = (response as? HTTPURLResponse)?.statusCode, !(200..<300).contains(status)
        else { return }
        var data = Data()
        for try await byte in bytes { data.append(byte) }
        let object = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
        throw Failure(
            message: object?["message"] as? String ?? "Covalent answered \(status).",
            code: object?["error"] as? String)
    }
}
