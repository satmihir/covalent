import type { RefObject } from "react";
import type { Chat } from "./api";
import type { CodingDot } from "./codingStatus";
import { ArchiveIcon, ConnectIcon, DeleteIcon, IncognitoIcon, MemoryIcon, Logo, NewChatIcon, ProfileIcon } from "./icons";

type Props = {
  chats: Chat[];
  codingDots: ReadonlyMap<string, CodingDot>;
  currentId: string | null;
  sidebarRef: RefObject<HTMLElement | null>;
  persistent: boolean;
  open: boolean;
  collapsed: boolean;
  onSelect: (id: string) => void;
  onNew: () => void;
  onIncognito: () => void;
  onArchive: (id: string) => void;
  onDelete: (id: string) => void;
  onPersonalize: () => void;
  onMemory: () => void;
  onConnections: () => void;
  onClose: () => void;
};

const DAY = 24 * 60 * 60 * 1000;

/** Group places a chat under a recency heading, measured from local midnight. */
function group(ms: number, midnight: number): string {
  if (ms >= midnight) return "Today";
  if (ms >= midnight - DAY) return "Yesterday";
  if (ms >= midnight - 7 * DAY) return "Previous 7 days";
  if (ms >= midnight - 30 * DAY) return "Previous 30 days";
  return "Older";
}

const CODING_LABEL: Record<CodingDot, string> = {
  active: "Coding in progress",
  unread: "Unread coding reply",
  idle: "No coding in progress; all replies seen",
};

export function Sidebar({ chats, codingDots, currentId, sidebarRef, persistent, open, collapsed, onSelect, onNew, onIncognito, onArchive, onDelete, onPersonalize, onMemory, onConnections, onClose }: Props) {
  const midnight = new Date().setHours(0, 0, 0, 0);
  const groups: { label: string; chats: Chat[] }[] = [];
  for (const chat of chats) {
    const label = group(chat.updated_at_ms, midnight);
    const last = groups[groups.length - 1];
    if (last?.label === label) last.chats.push(chat);
    else groups.push({ label, chats: [chat] });
  }

  return (
    <>
      <div className={`scrim ${open ? "visible" : ""}`} onClick={onClose} />
      <aside ref={sidebarRef} id="chat-sidebar" className={`sidebar ${open ? "open" : ""}`} hidden={collapsed} inert={!persistent && !open}>
        <div className="sidebar-head">
          <a
            className="brand"
            href="/"
            onClick={(e) => {
              e.preventDefault();
              onNew();
            }}
          >
            <Logo />
            <span>Covalent</span>
          </a>
          <div className="sidebar-actions">
            <button className="icon-button" onClick={onIncognito} title="New incognito chat" aria-label="New incognito chat">
              <IncognitoIcon />
            </button>
            <button className="icon-button" onClick={onNew} title="New chat" aria-label="New chat">
              <NewChatIcon />
            </button>
          </div>
        </div>
        <nav className="chat-list">
          {groups.map((g) => (
            <section key={g.label}>
              <h2>{g.label}</h2>
              {g.chats.map((chat) => {
                const dot = codingDots.get(chat.id);
                const status = dot && CODING_LABEL[dot];
                return (
                  <div key={chat.id} className={`chat-row ${chat.id === currentId ? "active" : ""}`}>
                    <a
                      href={`/c/${chat.id}`}
                      className="chat-link"
                      aria-label={status ? `${chat.title ?? "New chat"}: ${status}` : undefined}
                      title={status}
                      onClick={(e) => {
                        e.preventDefault();
                        onSelect(chat.id);
                      }}
                    >
                      {chat.title ?? <span className="untitled">New chat</span>}
                    </a>
                    {dot && <span className={`coding-dot ${dot}`} title={status} aria-hidden="true" />}
                    <button
                      className="row-action"
                      onClick={() => onArchive(chat.id)}
                      title="Archive"
                      aria-label={`Archive ${chat.title ?? "chat"}`}
                    >
                      <ArchiveIcon />
                    </button>
                    <button
                      className="row-action"
                      onClick={() => onDelete(chat.id)}
                      title="Delete"
                      aria-label={`Delete ${chat.title ?? "chat"}`}
                    >
                      <DeleteIcon />
                    </button>
                  </div>
                );
              })}
            </section>
          ))}
          {chats.length === 0 && <p className="chat-list-empty">Your chats will appear here.</p>}
        </nav>
        <div className="sidebar-foot">
          <button className="profile-button" onClick={onConnections}>
            <ConnectIcon />
            <span>Connections</span>
          </button>
          <button className="profile-button" onClick={onMemory}>
            <MemoryIcon />
            <span>Memory</span>
          </button>
          <button className="profile-button" onClick={onPersonalize}>
            <ProfileIcon />
            <span>Personalization</span>
          </button>
        </div>
      </aside>
    </>
  );
}
