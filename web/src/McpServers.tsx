import { useState } from "react";
import { CloseIcon } from "./icons";

const noticeKey = "covalent.mcpNotice.v1";
export const disclosure = "Registered reads, including snapshots, can run without approval. Other calls require approval. The Covalent server privately caches image previews. The model provider may receive untrusted tool metadata and results, including previews, now and in later turns.";

export function useMcpNotice(servers: string[] | null) {
  const key = JSON.stringify(servers);
  const [seen, setSeen] = useState(() => {
    try { return localStorage.getItem(noticeKey); } catch { return null; }
  });
  return seen === key ? null : () => {
    setSeen(key);
    try { localStorage.setItem(noticeKey, key); } catch { /* Session only. */ }
  };
}

export function McpServers({ servers, disabled, busy, error, onToggle, onClose }: {
  servers: string[];
  disabled: string[];
  busy: boolean;
  error: string | null;
  onToggle: (alias: string, enabled: boolean) => void;
  onClose: () => void;
}) {
  return (
    <aside className="files" aria-label="MCP servers" onKeyDown={(event) => { if (event.key === "Escape") onClose(); }}>
      <div className="files-head">
        <span className="files-title">MCP servers · This chat</span>
        <button autoFocus className="icon-button" onClick={onClose} aria-label="Close MCP servers"><CloseIcon /></button>
      </div>
      <div className="mcp-settings">
        {servers.map((alias) => (
          <label key={alias}>
            <bdi>{alias}</bdi>
            <input type="checkbox" role="switch" checked={!disabled.includes(alias)} disabled={busy}
              onChange={(event) => onToggle(alias, event.target.checked)} />
          </label>
        ))}
        {error && <p role="alert">{error}</p>}
        <p>{disclosure}</p>
        <p>Turning off a server prevents new calls. It doesn’t remove earlier results from this chat.</p>
      </div>
    </aside>
  );
}
