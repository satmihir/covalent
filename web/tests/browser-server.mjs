// Isolated browser fixture: the production build and real HTTP/SSE, with no model,
// credentials, live server, or other coding sessions involved.
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import { resolve, extname } from "node:path";

const root = resolve("dist");
const streams = new Set();
const ids = ["active", "unread", "idle", "stopped", "never"];
const chats = ids.map((id) => ({
  id, title: `${id} thread`, created_at_ms: Date.now(), updated_at_ms: Date.now(),
  model: null, effort: null, archived_at_ms: null, workspace: null,
}));
const initialStatus = () => ({
  active: { active: true, reply_ids: [] },
  unread: { active: false, reply_ids: ["reply-unread"] },
  idle: { active: false, reply_ids: ["reply-idle"] },
  stopped: { active: false, reply_ids: [] },
});
let status = initialStatus();
const notice = (id, chat_id) => ({
  id, chat_id, role: "notice", text: "Coding session finished.", status: "complete",
  has_coding_reply: true, reason: null, created_at_ms: Date.now(),
  sources: [], images: [], activity: [], attachments: [],
});
const emit = (event) => {
  for (const stream of streams) stream.write(`data: ${JSON.stringify(event)}\n\n`);
};

createServer(async (req, res) => {
  const path = new URL(req.url, "http://localhost").pathname;
  const json = (value, code = 200) => {
    res.writeHead(code, { "content-type": "application/json" });
    res.end(JSON.stringify(value));
  };
  if (path === "/api/events") {
    res.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
    res.write(": connected\n\n");
    streams.add(res);
    req.on("close", () => streams.delete(res));
    return;
  }
  if (path === "/__fixture/reset") { status = initialStatus(); return json({}); }
  if (path === "/__fixture/status") {
    let body = "";
    for await (const chunk of req) body += chunk;
    Object.assign(status, JSON.parse(body));
    emit({ type: "coding_status" });
    return json({});
  }
  if (path === "/api/chats") return json({ chats });
  if (path === "/api/coding-status") return json({ chats: status });
  if (path === "/api/models") return json({ models: [], default: null, default_effort: null });
  if (path === "/api/voice") return json({ available: false });
  const reply = path.match(/^\/api\/chats\/([^/]+)\/coding-replies\/([^/]+)$/);
  if (reply) {
    // A failed fetch must not mark a reply seen.
    if (reply[2] === "failed-reply") return json({ message: "Reply unavailable" }, 500);
    return json({ text: `Full coding reply for ${reply[2]}.` });
  }
  const chat = path.match(/^\/api\/chats\/([^/]+)$/);
  if (chat) return json({
    chat: chats.find((c) => c.id === chat[1]), previews: {},
    messages: (status[chat[1]]?.reply_ids ?? []).map((id) => notice(id, chat[1])),
  });
  if (path.startsWith("/api/")) return json({ message: `Unexpected API request: ${path}` }, 404);
  const file = path.startsWith("/assets/") ? resolve(root, `.${path}`) : resolve(root, "index.html");
  if (!file.startsWith(`${root}/`)) return json({}, 404);
  try {
    const bytes = await readFile(file);
    res.writeHead(200, { "content-type": ({ ".js": "text/javascript", ".css": "text/css", ".html": "text/html" })[extname(file)] ?? "application/octet-stream" });
    res.end(bytes);
  } catch { json({}, 404); }
}).listen(5187, "127.0.0.1");
