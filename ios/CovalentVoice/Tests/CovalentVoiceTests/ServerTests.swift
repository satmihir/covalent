@testable import CovalentVoice
import Foundation
import Testing

@Test(arguments: [
    ("https://mac.tail1234.ts.net", "https://mac.tail1234.ts.net"),
    ("  http://127.0.0.1:7420\n", "http://127.0.0.1:7420"),
    ("mac.tail1234.ts.net", "https://mac.tail1234.ts.net"),
    ("192.168.1.20:7420", "https://192.168.1.20:7420"),
])
func anAddressAsTypedBecomesTheServersBase(typed: String, base: String) {
    #expect(Server(address: typed)?.base.absoluteString == base)
}

@Test(arguments: ["", "   ", "ftp://mac.example", "https://", "not an address"])
func whatIsNotAnHttpAddressIsRefused(typed: String) {
    #expect(Server(address: typed) == nil)
}

@Test
func aSpokenSendFindsItsOwnReplyEvenWithLaterMessages() throws {
    let first = [
        ["id": "request", "role": "user", "chat_id": "a"],
        ["id": "reply", "role": "assistant", "chat_id": "a"],
        ["id": "notice", "role": "notice", "chat_id": "a"],
    ]
    let replay = first + [
        ["id": "next", "role": "user", "chat_id": "a"],
        ["id": "later", "role": "assistant", "chat_id": "a"],
    ]
    let reply = Server.Reply(chatId: "a", replyId: "reply")
    #expect(try Server.pairedReply(["messages": first], chatId: "a", requestId: "request") == reply)
    #expect(try Server.pairedReply(["messages": replay], chatId: "a", requestId: "request") == reply)
    #expect(throws: Server.Failure.self) {
        try Server.pairedReply(["messages": replay], chatId: "b", requestId: "request")
    }
}

@Test
func mcpConsentStatusIsRequestedWithoutCache() throws {
    let server = try #require(Server(address: "https://mac.tail1234.ts.net"))
    let request = server.mcpConsentRequest(chatId: "chat")
    #expect(request.url?.path == "/api/chats/chat/mcp-consent/status")
    #expect(request.httpMethod == "GET")
    #expect(request.cachePolicy == .reloadIgnoringLocalCacheData)
    #expect(request.value(forHTTPHeaderField: "Cache-Control") == "no-cache, no-store")
}

@Test(arguments: [(false, false), (true, false), (true, true)])
func mcpConsentStatusDecodesOnlyTheTwoFlags(enabled: Bool, pending: Bool) throws {
    let data = Data("{\"enabled\":\(enabled),\"pending\":\(pending)}".utf8)
    let status = try Server.decodeMCPConsentStatus(data, response: consentResponse(200, "application/json"))
    #expect(status?.enabled == enabled)
    #expect(status?.pending == pending)
}

@Test
func olderServerFallbackIsDistinctFromMissingChatAndMalformedStatus() throws {
    let html = Data("<title>Covalent</title><div id=\"root\"></div>".utf8)
    #expect(try Server.decodeMCPConsentStatus(html, response: consentResponse(200, "text/html")) == nil)
    #expect(try Server.decodeMCPConsentStatus(Data(), response: consentResponse(404, "text/plain")) == nil)
    #expect(throws: Server.Failure.self) {
        try Server.decodeMCPConsentStatus(Data("{\"error\":\"not_found\"}".utf8), response: consentResponse(404, "application/json"))
    }
    #expect(throws: Server.Failure.self) {
        try Server.decodeMCPConsentStatus(Data("{\"enabled\":true}".utf8), response: consentResponse(200, "application/json"))
    }
    #expect(throws: Server.Failure.self) {
        try Server.decodeMCPConsentStatus(html, response: consentResponse(401, "text/html"))
    }
}

private func consentResponse(_ statusCode: Int, _ type: String) -> HTTPURLResponse {
    HTTPURLResponse(
        url: URL(string: "https://mac.tail1234.ts.net/api/chats/chat/mcp-consent/status")!,
        statusCode: statusCode, httpVersion: nil, headerFields: ["Content-Type": type])!
}
