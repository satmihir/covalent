import { lazy, Suspense, useCallback, useEffect, useMemo, useReducer, useRef, useState } from "react";
import {
  api,
  ApiError,
  describe,
  type Chat,
  type CodingStatus,
  type Message,
  type Model,
  type Preview,
  type PreviewEvent,
  type ServerEvent,
} from "./api";
import { play, type Playback } from "./audio";
import { CODING_READ_PREFIX, codingDots, codingReads, codingStatusRefresh } from "./codingStatus";
import { Connections } from "./Connections";
import { Composer } from "./Composer";
import { trimConversationText, boundAnswerValue, shouldBindAnswer, equalWidgetData, validAnswerValue, isConfirmationAnswer, messageConfirmation, pendingConfirmation, reconcile, upsert, type ConfirmationAttempt, type ConfirmationValue } from "./confirmation";
import type { Reply, VoiceContext } from "./voiceLoop";

// Voice mode brings a speech detector and ONNX Runtime; they load when it is first opened.
const Voice = lazy(() => import("./Voice").then((m) => ({ default: m.Voice })));
import { accept } from "./attachments";
import { Files } from "./Files";
import { nativeApp, VOICE_ENDED } from "./nativeApp";
import { touched } from "./fileView";
import { FolderIcon, Logo, MenuIcon, NewChatIcon, SidebarIcon } from "./icons";
import { disclosure, McpServers, useMcpNotice } from "./McpServers";
import { ModelPicker } from "./ModelPicker";
import { emptyConsent, McpConsentState } from "./mcpConsent";
import type { Choice } from "./modelGrid";
import { pairedReply } from "./pairedReply";
import { Personalization } from "./Personalization";
import { Sidebar } from "./Sidebar";
import { Thread } from "./Thread";

type Notice = { text: string; tone: "error" | "info" };

const MODEL_KEY = "covalent.model";
const EFFORT_KEY = "covalent.effort";

// Match the drawer rule in styles.css; every other width has a persistent sidebar.
// The native WKWebView supplies voice UI, not a separate sidebar control.
const DRAWER_QUERY = "(max-width: 768px)";

/** Remembered reads this viewer's last model and effort for new chats; storage may be unavailable. */
function remembered(): Choice | null {
  try {
    const model = localStorage.getItem(MODEL_KEY);
    return model ? { model, effort: localStorage.getItem(EFFORT_KEY) } : null;
  } catch {
    return null;
  }
}

function remember(choice: Choice) {
  try {
    localStorage.setItem(MODEL_KEY, choice.model);
    localStorage.setItem(EFFORT_KEY, choice.effort ?? "");
  } catch {
    // Remembering the choice is a convenience only.
  }
}

function idFromPath(): string | null {
  return /^\/c\/([0-9a-f]{16})$/.exec(location.pathname)?.[1] ?? null;
}

/** Bump moves a chat to the top of the list as the most recently active. */
function bump(chats: Chat[], id: string): Chat[] {
  const chat = chats.find((c) => c.id === id);
  if (!chat) return chats;
  return [{ ...chat, updated_at_ms: Date.now() }, ...chats.filter((c) => c.id !== id)];
}

export function App() {
  const [chats, setChats] = useState<Chat[]>([]);
  // null until the first successful chat bootstrap; older servers may omit the aliases.
  const [mcpServers, setMcpServers] = useState<string[] | null>(null);
  // null until the user changes a new chat's servers: the server then applies its defaults.
  const [newDisabled, setNewDisabled] = useState<string[] | null>(null);
  const [mcpOptIn, setMcpOptIn] = useState<string[]>([]);
  const [mcpOpen, setMcpOpen] = useState(false);
  const [mcpError, setMcpError] = useState<string | null>(null);
  const mcpButton = useRef<HTMLButtonElement>(null);
  const dismissMcp = useMcpNotice(mcpServers);
  const [savingSettings, setSavingSettings] = useState(false);
  const settingsRevision = useRef(0);
  // Preserve events received while a snapshot or settings response was in flight.
  const mcpRevision = useRef(0);
  const mcpUpdates = useRef(new Map<string, { revision: number; disabled: string[] }>());
  const mergeMcp = useCallback(() => {
    const revision = mcpRevision.current;
    return (chat: Chat) => {
      const update = mcpUpdates.current.get(chat.id);
      return update && update.revision > revision ? { ...chat, mcp_disabled: update.disabled } : chat;
    };
  }, []);
  const bootstrapping = mcpServers === null;
  const mcpConfigured = useRef(false);
  const [chatId, setChatId] = useState<string | null>(idFromPath);
  const [codingStatus, setCodingStatus] = useState<CodingStatus>({});
  const [refreshCodingStatus] = useState(() => codingStatusRefresh(api.codingStatus, setCodingStatus));
  const [reads] = useState(() => codingReads(() => localStorage));
  const [readRevision, updateReads] = useReducer((revision: number) => revision + 1, 0);
  const dots = useMemo(() => codingDots(codingStatus, reads.has), [codingStatus, reads, readRevision]);
  const viewCodingReply = useCallback((id: string) => {
    reads.record(id);
    updateReads();
  }, [reads]);
  const [messages, setMessages] = useState<Message[]>([]);
  const [draft, setDraft] = useState("");
  const draftRef = useRef(draft);
  draftRef.current = draft;
  const draftBinding = useRef<{ chatId: string | null; id: string | null } | null>(null);
  const [, updateBinding] = useReducer((n: number) => n + 1, 0);
  const [dictating, setDictating] = useState(false);
  const [sending, setSending] = useState(false);
  const sendLock = useRef(false);
  const typedAttempt = useRef<{ chatId: string | null; text: string; spoken: boolean; binding: string | null; requestId: string } | null>(null);
  const [confirmationAttempts, setConfirmationAttempts] = useState<Record<string, ConfirmationAttempt>>({});
  const attempts = useRef<Record<string, ConfirmationAttempt>>({});
  const connected = useRef(false);
  const connectionEpoch = useRef(0);
  const [readyChat, setReadyChat] = useState<string | null>(null);
  // Attachments wait here until the message they belong to is sent.
  const [attached, setAttached] = useState<File[]>([]);
  const [dropping, setDropping] = useState(false);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [sidebarOpen, setSidebarOpen] = useState(false);
  const sidebarOpenRef = useRef(sidebarOpen);
  sidebarOpenRef.current = sidebarOpen;
  const [persistentSidebar, setPersistentSidebar] = useState(() => !window.matchMedia(DRAWER_QUERY).matches);
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const sidebarRef = useRef<HTMLElement>(null);
  const sidebarToggleRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    const query = window.matchMedia(DRAWER_QUERY);
    const update = () => {
      const persistent = !query.matches;
      // Capture focus before making a closed drawer inert. Keep a focused link visible
      // on entry to the drawer; return to the persistent layout expanded.
      setSidebarOpen(!persistent && !!sidebarRef.current?.contains(document.activeElement));
      setSidebarCollapsed(false);
      setPersistentSidebar(persistent);
    };
    update();
    query.addEventListener("change", update);
    return () => query.removeEventListener("change", update);
  }, []);
  const collapsed = persistentSidebar && sidebarCollapsed;
  const closeSidebar = useCallback(() => {
    // Touch navigation and scrim clicks may already have blurred the drawer link.
    // Use a ref so navigation callbacks stay stable when the layout or drawer changes.
    if (window.matchMedia(DRAWER_QUERY).matches && sidebarOpenRef.current) {
      sidebarToggleRef.current?.focus();
    }
    setSidebarOpen(false);
  }, []);
  const [personalizing, setPersonalizing] = useState(false);
  const [connecting, setConnecting] = useState(false);
  // openChat is the open chat as last read, including an archived one the sidebar omits.
  const [openChat, setOpenChat] = useState<Chat | null>(null);
  const [models, setModels] = useState<Model[]>([]);
  const [defaultChoice, setDefaultChoice] = useState<Choice | null>(null);
  const [newChoice, setNewChoice] = useState<Choice | null>(remembered);
  const current = useRef(chatId);
  const selection = useRef(0);
  // Previews change many times a second; the ref is applied at once and shown once per frame.
  const previewRef = useRef<Record<string, Preview>>({});
  const [previews, setPreviews] = useState<Record<string, Preview>>({});
  const queued = useRef<PreviewEvent[]>([]);
  const frame = useRef(0);
  const [voice, setVoice] = useState(false);
  const [speaking, setSpeaking] = useState<string | null>(null);
  const playback = useRef<Playback | null>(null);
  // Voice mode replaces the composer; voiceReply is the reply it is waiting on or reading.
  const [voiceMode, setVoiceMode] = useState(false);
  const voiceOpen = useRef(false);
  const [voiceReply, setVoiceReply] = useState<string | null>(null);
  // The files panel stays open from chat to chat; the file it shows belongs to one chat.
  const [filesOpen, setFilesOpen] = useState(false);
  const [file, setFile] = useState<string | null>(null);
  // Voice mode asks about replies from callbacks, between renders.
  const messagesRef = useRef<Message[]>([]);
  messagesRef.current = messages;

  const captureBinding = () => ({ chatId: current.current, id: pendingConfirmation(messagesRef.current) });
  const changeDraft = (text: string) => {
    if (trimConversationText(text) && !draftBinding.current) draftBinding.current = captureBinding();
    if (!trimConversationText(text)) draftBinding.current = null;
    draftRef.current = text;
    setDraft(text);
  };
  const beginDictation = () => {
    if (!draftBinding.current) draftBinding.current = captureBinding();
  };

  const stopSpeaking = useCallback(() => {
    playback.current?.stop();
    playback.current = null;
    setSpeaking(null);
  }, []);

  const closeVoiceMode = useCallback(() => {
    if (voiceOpen.current) {
      voiceOpen.current = false;
      nativeApp?.postMessage({ voice: null });
    }
    setVoiceMode(false);
    setVoiceReply(null);
  }, []);

  const [mcpView, setMcpView] = useState(emptyConsent);
  const [consent] = useState(() => new McpConsentState({
    get: api.mcpConsent,
    post: api.mcpDecide,
    rejected: (error) => error instanceof ApiError && error.status >= 400 && error.status < 500 && error.status !== 408,
    publish: (view) => {
      if (view.blocked) {
        closeVoiceMode();
        stopSpeaking();
      }
      setMcpView(view);
    },
  }));
  const voiceAllowed = () => voiceOpen.current && !consent.view.blocked;

  const showPreviews = useCallback((next: Record<string, Preview>) => {
    previewRef.current = next;
    setPreviews(next);
  }, []);

  const select = useCallback(
    (id: string | null) => {
      selection.current++;
      current.current = id;
      consent.select(id);
      setChatId(id);
      setMessages([]);
      setReadyChat(null);
      setOpenChat(null);
      setNewDisabled(null);
      setMcpOpen(false);
      setMcpError(null);
      showPreviews({});
      setNotice(null);
      closeSidebar();
      stopSpeaking();
      closeVoiceMode();
      setFile(null);
      setAttached([]);
    },
    [showPreviews, stopSpeaking, closeSidebar, closeVoiceMode, consent],
  );

  const load = useCallback(
    async (id: string) => {
      const epoch = connectionEpoch.current;
      const target = selection.current;
      try {
        const revision = settingsRevision.current;
        const merge = mergeMcp();
        const snapshot = await api.chat(id);
        if (current.current !== id || selection.current !== target) return null;
        if (snapshot.chat.archived_at_ms != null) {
          consent.select(null);
          closeVoiceMode();
        } else {
          for (const message of snapshot.messages) {
            if (message.role === "assistant" && (message.status !== "pending" || message.mcp_effect_unknown)) consent.end(message.id);
          }
          if (mcpConfigured.current) void consent.refresh();
        }
        // A read started before a settings write must not undo its response.
        if (revision === settingsRevision.current) setOpenChat(merge(snapshot.chat));
        setMessages((list) => reconcile(snapshot.messages, list, id));
        showPreviews(snapshot.previews);
        if (connected.current && epoch === connectionEpoch.current) setReadyChat(id);
        return snapshot;
      } catch (error) {
        if (current.current === id && selection.current === target) setNotice({ text: describe(error), tone: "error" });
        return null;
      }
    },
    [closeVoiceMode, consent, mergeMcp, showPreviews],
  );

  const refreshedConflicts = useRef(new Set<string>());
  useEffect(() => {
    if (messages.some((m) => m.widgetConflict && !refreshedConflicts.current.has(m.id))) {
      for (const message of messages) if (message.widgetConflict) refreshedConflicts.current.add(message.id);
      if (current.current) void load(current.current);
    }
  }, [messages, load]);

  /** FlushPreviews applies queued preview events in order; a missed one means reloading the chat. */
  const flushPreviews = useCallback(() => {
    frame.current = 0;
    const next = { ...previewRef.current };
    let gap = false;
    for (const event of queued.current.splice(0)) {
      if (event.chat_id !== current.current) continue;
      if (messagesRef.current.some((m) => m.id === event.message_id && m.status !== "pending")) continue;
      const known = next[event.message_id];
      const seq = known?.seq ?? 0;
      if (event.seq <= seq) continue;
      if (event.seq > seq + 1) {
        gap = true;
        continue;
      }
      next[event.message_id] = {
        seq: event.seq,
        text: event.restarted || !known ? event.text : known.text + event.text,
        searching: event.searching,
        generating: event.generating,
        activity: known?.activity ?? [],
      };
    }
    showPreviews(next);
    if (gap && current.current) {
      connectionEpoch.current++;
      setReadyChat(null);
      if (mcpConfigured.current) void consent.refresh(true);
      void load(current.current);
    }
  }, [consent, load, showPreviews]);

  const open = useCallback(
    (id: string | null, push = true) => {
      if (push) history.pushState(null, "", id ? `/c/${id}` : "/");
      select(id);
      if (id) {
        if (mcpConfigured.current) void consent.refresh(true, true);
        void load(id);
      }
    },
    [consent, select, load],
  );

  const refreshChats = useCallback(async () => {
    const merge = mergeMcp();
    const { chats, mcp_servers, mcp_opt_in } = await api.chats();
    if (!Array.isArray(chats) || (mcp_servers !== undefined && (!Array.isArray(mcp_servers) || mcp_servers.some((alias) => typeof alias !== "string")))) {
      throw new Error("Could not load chat settings.");
    }
    const enabled = !!mcp_servers?.length;
    const newlyEnabled = enabled && !mcpConfigured.current;
    mcpConfigured.current = enabled;
    setChats(chats.map(merge));
    setMcpServers(mcp_servers ?? []);
    setMcpOptIn(mcp_opt_in ?? []);
    // An existing chat may already be waiting for approval when this page opens.
    if (newlyEnabled) void consent.refresh(true, true);
  }, [consent, mergeMcp]);

  const resync = useCallback(() => {
    connectionEpoch.current++;
    setReadyChat(null);
    refreshChats().catch(() => {});
    void refreshCodingStatus();
    if (mcpConfigured.current || consent.view.blocked) void consent.refresh(true);
    if (current.current) void load(current.current);
  }, [consent, load, refreshChats, refreshCodingStatus]);

  useEffect(() => {
    refreshChats().catch((error) => setNotice({ text: describe(error), tone: "error" }));
    void refreshCodingStatus();
    const onStorage = (event: StorageEvent) => {
      if (event.key === null || event.key.startsWith(CODING_READ_PREFIX)) updateReads();
    };
    addEventListener("storage", onStorage);
    api.models().then(({ models, default: fallback, default_effort }) => {
      setModels(models);
      setDefaultChoice(fallback ? { model: fallback, effort: default_effort } : null);
      // A remembered model this server no longer offers falls back to the default, and a
      // remembered effort the model does not take to the model's own.
      setNewChoice((chosen) => {
        const model = models.find((m) => m.id === chosen?.model);
        if (!chosen || !model) return null;
        const kept = chosen.effort !== null && model.efforts.includes(chosen.effort);
        return { model: model.id, effort: kept ? chosen.effort : model.effort };
      });
    }, () => {});
    api.voice().then(setVoice, () => {});
    open(idFromPath(), false);
    const onPop = () => open(idFromPath(), false);
    addEventListener("popstate", onPop);
    return () => {
      removeEventListener("popstate", onPop);
      removeEventListener("storage", onStorage);
      consent.select(null);
      closeVoiceMode();
    };
  }, [closeVoiceMode, consent, open, refreshChats, refreshCodingStatus]);

  useEffect(() => {
    const source = new EventSource("/api/events");
    // Events are not replayed. Take a snapshot after subscribing, including on first open,
    // so a completion between the initial load and the subscription isn't missed.
    source.onopen = () => { connected.current = true; connectionEpoch.current++; resync(); };
    source.onerror = () => {
      connected.current = false;
      connectionEpoch.current++;
      setReadyChat(null);
      if (consent.view.blocked || consent.view.attempt) void consent.refresh(true);
    };
    const foreground = () => { if (document.visibilityState === "visible") resync(); };
    document.addEventListener("visibilitychange", foreground);
    source.onmessage = (e) => {
      const event = JSON.parse(e.data) as ServerEvent;
      if (event.type === "message") {
        if (event.message.chat_id === current.current) {
          if (event.message.role === "assistant" && (event.message.status !== "pending" || event.message.mcp_effect_unknown)) {
            consent.end(event.message.id);
            if (mcpConfigured.current) void consent.refresh();
          }
          setMessages((list) => upsert(list, event.message));
          // The final reply replaces its preview, including a stopped reply's partial text.
          const { [event.message.id]: _done, ...rest } = previewRef.current;
          showPreviews(rest);
        }
      } else if (event.type === "admitted") {
        // A message this page sent is already shown, and its own send response reconciles it.
        const [user] = event.messages;
        if (event.chat_id === current.current) {
          setMessages((list) => (list.some((m) => m.id === `local:${user.id}`) ? list : event.messages.reduce(upsert, list)));
          if (mcpConfigured.current) void consent.refresh();
        }
        setChats((list) => bump(list, event.chat_id));
      } else if (event.type === "preview") {
        queued.current.push(event);
        if (!frame.current) frame.current = requestAnimationFrame(flushPreviews);
      } else if (event.type === "activity") {
        // Each event carries the whole list, so the latest one is all that matters.
        if (event.chat_id === current.current) {
          const known = previewRef.current[event.message_id];
          const empty = { seq: 0, text: "", searching: false, generating: false };
          showPreviews({ ...previewRef.current, [event.message_id]: { ...(known ?? empty), activity: event.activity } });
        }
      } else if (event.type === "title") {
        setChats((list) => list.map((c) => (c.id === event.chat_id ? { ...c, title: event.title } : c)));
      } else if (event.type === "archived") {
        setChats((list) => list.filter((c) => c.id !== event.chat_id));
        if (event.chat_id === current.current) {
          consent.select(null);
          closeVoiceMode();
          void load(event.chat_id);
        }
      } else if (event.type === "coding_status") {
        void refreshCodingStatus();
      } else if (event.type === "mcp_servers") {
        const { chat_id, mcp_disabled } = event;
        mcpUpdates.current.set(chat_id, { revision: ++mcpRevision.current, disabled: mcp_disabled });
        const update = (chat: Chat) => chat.id === chat_id ? { ...chat, mcp_disabled } : chat;
        setChats((list) => list.map(update));
        setOpenChat((chat) => chat && update(chat));
      } else if (event.type === "mcp_consent") {
        if (event.chat_id === current.current && typeof event.pending === "boolean") void consent.refresh(true, event.pending);
      } else {
        resync();
      }
    };
    return () => {
      source.close();
      connected.current = false;
      document.removeEventListener("visibilitychange", foreground);
      cancelAnimationFrame(frame.current);
      frame.current = 0;
    };
  }, [closeVoiceMode, consent, resync, flushPreviews, showPreviews, refreshCodingStatus]);

  // In the iPhone app, voice mode is the app's: it says when it has ended, and is told when
  // this page ends it, by switching chats for one.
  useEffect(() => {
    const ended = (event: Event) => {
      voiceOpen.current = false;
      closeVoiceMode();
      const reason = (event as CustomEvent<string | null>).detail;
      if (reason) setNotice({ text: reason, tone: "error" });
    };
    addEventListener(VOICE_ENDED, ended);
    return () => removeEventListener(VOICE_ENDED, ended);
  }, [closeVoiceMode]);

  /** OpenedChat returns the open chat's ID, creating the chat when a new one is showing. */
  const openedChat = async (): Promise<string> => {
    if (current.current) return current.current;
    const epoch = connectionEpoch.current;
    const target = selection.current;
    const merge = mergeMcp();
    const chat = merge(await api.create(newChoice?.model ?? null, newChoice?.effort ?? null, newDisabled ?? undefined));
    setChats((list) => [chat, ...list]);
    if (selection.current !== target || current.current) throw new Error("The active chat changed.");
    // A chat made while events are arriving starts empty and in step: there is no snapshot to wait for.
    if (connected.current && epoch === connectionEpoch.current) setReadyChat(chat.id);
    setOpenChat(chat);
    current.current = chat.id;
    consent.select(chat.id);
    setChatId(chat.id);
    history.pushState(null, "", `/c/${chat.id}`);
    return chat.id;
  };

  /** Send posts a message, creating the chat first if needed, and returns where its reply is.
   *  New files are uploaded first; files a retried message already sent are named again. */
  const send = async (
    text: string,
    spoken = false,
    { files = [], paths = [], binding = draftBinding.current }: { files?: File[]; paths?: string[]; binding?: { chatId: string | null; id: string | null } | null } = {},
  ): Promise<Reply | null> => {
    if (settingsPending || consent.view.blocked || (spoken && !voiceAllowed())) return null;
    const selected = selection.current;
    // VoiceLoop owns concurrent utterances and barge-in; do not serialize its sends.
    if (!spoken && sendLock.current) return null;
    const target = binding ?? { chatId: current.current, id: null };
    const prior = typedAttempt.current;
    const replay = !files.length && !paths.length && !!prior && prior.chatId === current.current && prior.text === text && prior.spoken === spoken && prior.binding === target.id;
    // Route every spoken generic answer to its captured widget, including raw model-fallback speech.
    // Looking at the latest question only detects a changed target; it must never rebind the utterance.
    const binary = replay || shouldBindAnswer(messagesRef.current, target.id, text, files.length + paths.length, spoken) ||
      shouldBindAnswer(messagesRef.current, pendingConfirmation(messagesRef.current), text, files.length + paths.length, spoken) ||
      // If a generic question vanished during an utterance, never silently send that utterance unbound.
      (!!target.id && !files.length && !paths.length && !messagesRef.current.some((m) => messageConfirmation(m)?.id === target.id));
    if (binary && !replay && (target.chatId !== current.current || target.id !== pendingConfirmation(messagesRef.current))) {
      setNotice({ text: "The question changed. Review it before sending this answer.", tone: "error" });
      return null;
    }
    if (binary && current.current && (readyChat !== current.current || !connected.current)) {
      setNotice({ text: "Reconnect and synchronize the conversation before sending this answer.", tone: "error" });
      return null;
    }
    if (showMcpDisclosure) dismissMcp();
    const requestId = replay ? prior.requestId : crypto.randomUUID();
    if (binary) typedAttempt.current = { chatId: current.current, text, spoken, binding: target.id, requestId };
    if (!spoken) {
      sendLock.current = true;
      setSending(true);
    }
    const now = Date.now();
    const optimistic: Message[] = [
      { id: requestId, chat_id: chatId ?? "", role: "user", text, status: "complete", reason: null, created_at_ms: now, sources: [], images: [], activity: [], attachments: [] },
      { id: `local:${requestId}`, chat_id: chatId ?? "", role: "assistant", text: "", status: "pending", reason: null, created_at_ms: now, sources: [], images: [], activity: [], attachments: [] },
    ];
    const isOptimistic = (m: Message) => optimistic.some((o) => o.id === m.id);
    setNotice(null);
    if (!binary) {
      setDraft("");
      draftBinding.current = null;
      setAttached([]);
    }
    setMessages((list) => [...list, ...optimistic]);
    let id = current.current;
    try {
      id = await openedChat();
      const uploaded = [...paths];
      for (const file of files) {
        uploaded.push((await api.upload(id, file)).path);
      }
      const sentTo = id;
      if (binary && typedAttempt.current) typedAttempt.current.chatId = sentTo;
      // Uncertainty is checked before an identical explicit replay, never rebound to a new question.
      if (replay && !(await load(sentTo))) throw new Error("Could not check the previous answer. Try checking again when connected.");
      if (selection.current !== selected || current.current !== sentTo || consent.view.blocked || (spoken && !voiceAllowed())) {
        throw new Error("The active reply changed before the message was sent.");
      }
      const server = await api.send(sentTo, requestId, text, spoken, uploaded, binary ? target.id : undefined);
      if (binary) {
        typedAttempt.current = null;
        if (!spoken && current.current === sentTo && trimConversationText(draftRef.current) === text) {
          setDraft("");
          draftBinding.current = null;
        }
      }
      if (current.current === sentTo && selection.current === selected) setMessages((list) => reconcile(server, list, sentTo));
      setChats((list) => bump(list, sentTo));
      const reply = pairedReply(server, id, requestId);
      return reply ? { chatId: id, replyId: reply.id } : null;
    } catch (error) {
      if (current.current !== id || selection.current !== selected) return null;
      setMessages((list) => list.filter((m) => !isOptimistic(m)));
      if (spoken && !voiceAllowed()) return null;
      if (!spoken && (!binary || trimConversationText(draftRef.current) === text)) {
        setDraft(text);
        draftBinding.current = target;
      }
      if (!binary) setAttached(files);
      setNotice({ text: describe(error), tone: "error" });
      if (binary && id) await load(id);
      return null;
    } finally {
      if (!spoken) {
        sendLock.current = false;
        setSending(false);
      }
    }
  };

  const sendSpoken = async (text: string, binding: VoiceContext | null = null) => {
    const reply = await send(text, true, { binding });
    if (!voiceAllowed() || (reply && current.current !== reply.chatId)) return null;
    if (reply) setVoiceReply(reply.replyId);
    return reply;
  };

  /** Pending reports whether a reply is unfinished; one not shown yet was only just sent. */
  const pending = (replyId: string) => {
    const reply = messagesRef.current.find((m) => m.id === replyId);
    return reply ? reply.status === "pending" : true;
  };

  const startVoiceMode = async () => {
    if (settingsPending || consent.view.blocked || voiceOpen.current) return;
    const selected = selection.current;
    stopSpeaking();
    setNotice(null);
    setVoiceReply(null);
    if (showMcpDisclosure) dismissMcp();
    if (nativeApp) {
      setSavingSettings(true);
      // The app talks in a chat that exists, so a new one is created before it starts.
      try {
        const id = await openedChat();
        if (selection.current !== selected || consent.view.blocked || voiceOpen.current) return;
        nativeApp.postMessage({ voice: id });
      } catch (error) {
        if (selection.current === selected) setNotice({ text: describe(error), tone: "error" });
        return;
      } finally {
        setSavingSettings(false);
      }
    }
    voiceOpen.current = true;
    setVoiceMode(true);
  };

  const chooseModel = async (model: string, effort: string) => {
    const choice = { model, effort };
    if (!chatId) {
      setNewChoice(choice);
      remember(choice);
      return;
    }
    if (consent.view.blocked || savingSettings) return;
    setSavingSettings(true);
    const selected = selection.current;
    try {
      const merge = mergeMcp();
      const chat = merge(await api.switchModel(chatId, model, effort));
      remember(choice);
      if (current.current === chatId && selection.current === selected) {
        consent.select(chatId);
        if (mcpConfigured.current) void consent.refresh(true, true);
        settingsRevision.current++;
        setOpenChat(chat);
      }
      setChats((list) => list.map((c) => (c.id === chat.id ? chat : c)));
    } catch (error) {
      setNotice({ text: describe(error), tone: "error" });
    } finally {
      setSavingSettings(false);
    }
  };

  const archive = async (id: string) => {
    try {
      await api.archive(id);
      setChats((list) => list.filter((c) => c.id !== id));
      if (current.current === id) open(null);
      setNotice({ text: `Chat archived. Continue it in a terminal with reagent --resume ${id}`, tone: "info" });
    } catch (error) {
      setNotice({ text: describe(error), tone: "error" });
    }
  };

  const retry = (reply: Message) => {
    if (reply.mcp_effect_unknown || current.current !== reply.chat_id || consent.view.blocked ||
        messagesRef.current.find((m) => m.id === reply.id)?.mcp_effect_unknown) return;
    const i = messages.indexOf(reply);
    if (i < 0) return;
    const prompt = messages
      .slice(0, i)
      .reverse()
      .find((m) => m.role === "user");
    if (prompt && !isConfirmationAnswer(prompt, messages)) void send(prompt.text, false, { paths: prompt.attachments.map((a) => a.path) });
  };

  // Attachments build on the latest list, since a paste and a drop can land before a render.
  const attach = (incoming: File[]) => {
    setAttached((current) => {
      const { files, refused } = accept(current, incoming);
      if (refused) setNotice({ text: refused, tone: "error" });
      return files;
    });
  };

  const speak = (reply: Message) => {
    const again = playback.current !== null && speaking === reply.id;
    stopSpeaking();
    if (again || !chatId || consent.view.blocked) return;
    const current = play(api.speechUrl(chatId, reply.id));
    playback.current = current;
    setSpeaking(reply.id);
    current.done
      .catch((error) => setNotice({ text: describe(error), tone: "error" }))
      .finally(() => {
        if (playback.current !== current) return;
        playback.current = null;
        setSpeaking(null);
      });
  };

  const stop = async () => {
    if (!chatId) return;
    const selected = selection.current;
    const runId = (consent.view.review?.approval ?? consent.view.attempt?.request.approval)?.run.run_id ??
      [...messagesRef.current].reverse().find((m) => m.role === "assistant" && m.status === "pending")?.id;
    if (runId) consent.beginCancel(runId);
    try {
      await api.cancel(chatId);
      if (runId && selection.current === selected) consent.end(runId);
    } catch (error) {
      if (selection.current !== selected) return;
      if (runId) consent.resume(runId);
      if (mcpConfigured.current) void consent.refresh(true);
      setNotice({ text: describe(error), tone: "error" });
    }
  };

  // A notice about a re:agent session can arrive while a reply is still being written.
  const last = [...messages].reverse().find((m) => m.role !== "notice");
  const running = last?.role === "assistant" && last.status === "pending";
  const title = chats.find((c) => c.id === chatId)?.title ?? openChat?.title;
  const empty = !chatId && messages.length === 0;
  const archived = openChat?.archived_at_ms != null;
  const settingsPending = bootstrapping || savingSettings || (!!mcpServers?.length && !!chatId && !openChat);
  const showMcp = !archived && !!mcpServers?.length && (!chatId || !!openChat);
  const disabledServers = chatId ? openChat?.mcp_disabled ?? [] : newDisabled ?? mcpOptIn;
  const enabledServers = mcpServers?.filter((alias) => !disabledServers.includes(alias)) ?? [];
  const showMcpDisclosure = showMcp && enabledServers.length > 0 && !!dismissMcp;
  const mcpBusy = settingsPending || running || sending || voiceMode || mcpView.blocked;
  const toggleMcp = async (server: string, enabled: boolean) => {
    if (mcpBusy || sendLock.current || consent.view.blocked || current.current !== chatId) return;
    if (!chatId) {
      setNewDisabled(enabled ? disabledServers.filter((alias) => alias !== server) : [...disabledServers, server]);
      return;
    }
    setSavingSettings(true);
    setMcpError(null);
    try {
      const merge = mergeMcp();
      const chat = merge(await api.setMcpServer(chatId, server, enabled));
      if (chat.id !== chatId) throw new Error("Could not verify MCP settings.");
      if (current.current === chatId) {
        settingsRevision.current++;
        setOpenChat(chat);
      }
      setChats((list) => list.map((c) => c.id === chat.id ? chat : c));
    } catch (error) {
      if (current.current === chatId) {
        setMcpError(describe(error));
        await load(chatId);
      }
    } finally {
      setSavingSettings(false);
    }
  };
  const checkMcp = !!chatId && !archived && ((!!mcpServers?.length && running) || mcpView.blocked || !!mcpView.attempt);
  useEffect(() => {
    if (!checkMcp) return;
    void consent.refresh();
    const poll = window.setInterval(() => void consent.refresh(), 2500);
    return () => clearInterval(poll);
  }, [chatId, checkMcp, consent]);
  const confirmationDisabled = archived ? "This chat is archived."
    : mcpView.blocked ? "Review the MCP tool call before answering."
    : voiceMode ? (messages.some((m) => messageConfirmation(m)?.type === "widget" && messageConfirmation(m)?.state === "pending")
      ? "Answer naturally, use an option's position, or answer fields in the order presented. Leave voice mode to use the form." : "Say Yes or No, or leave voice mode to tap.")
    : settingsPending ? "Wait for chat settings to load."
    : dictating ? "Finish dictation to use these buttons."
    : readyChat !== chatId || !connected.current ? "Reconnect and synchronize the conversation to answer."
    : messages.some((m) => m.role === "assistant" && m.status === "pending") || sending ? "Wait for the current reply before answering." : undefined;
  const boundDraft = draftBinding.current;
  const draftChanged = !!boundDraft && (boundAnswerValue(messages, boundDraft.id, draft, attached.length) !== null ||
    boundAnswerValue(messages, pendingConfirmation(messages), draft, attached.length) !== null) &&
    (boundDraft.chatId !== chatId || boundDraft.id !== pendingConfirmation(messages));

  const updateAttempt = (key: string, attempt: ConfirmationAttempt) => {
    attempts.current = { ...attempts.current, [key]: attempt };
    setConfirmationAttempts(attempts.current);
  };
  const checkConfirmation = async (message: Message) => {
    const widget = messageConfirmation(message);
    if (!widget) return;
    const key = `${message.chat_id}:${widget.id}`;
    const attempt = attempts.current[key];
    if (!attempt || attempt.state === "sending") return;
    const snapshot = await load(message.chat_id);
    if (!snapshot) return;
    const canonical = snapshot.messages.map(messageConfirmation).find((w) => w?.id === widget.id);
    updateAttempt(key, { ...attempt, state: canonical?.state === "pending" ? "retry" : "closed" });
  };
  const answerConfirmation = async (message: Message, value: ConfirmationValue) => {
    const widget = messageConfirmation(message);
    if (!widget || !validAnswerValue(widget, value) || widget.state !== "pending" || message.widgetConflict || confirmationDisabled || consent.view.blocked || sendLock.current ||
        pendingConfirmation(messagesRef.current) !== widget.id || current.current !== message.chat_id) return;
    const key = `${message.chat_id}:${widget.id}`;
    const previous = attempts.current[key];
    if (previous && (previous.state !== "retry" || !equalWidgetData(previous.value, value))) return;
    const requestId = previous?.requestId ?? crypto.randomUUID();
    updateAttempt(key, { requestId, value, state: "sending" });
    sendLock.current = true;
    setSending(true);
    try {
      const result = await api.respond(message.chat_id, widget.id, requestId, value);
      if (result.response_request_id !== requestId) throw new Error("The answer receipt did not match. Check the conversation.");
      if (current.current === message.chat_id) setMessages((list) => reconcile(result.messages, list, message.chat_id));
      setChats((list) => bump(list, message.chat_id));
      updateAttempt(key, { requestId, value, state: "closed" });
    } catch (error) {
      // A 404 is not a reason to post an unbound Yes. Refresh before offering an identical retry.
      const definitive = error instanceof ApiError && error.status >= 400 && error.status < 500;
      updateAttempt(key, { requestId, value, state: definitive ? "closed" : "checking", error: definitive
        ? `${describe(error)} You can write a new message instead.`
        : "The connection was lost. Your answer may have been sent." });
      if (definitive) await load(message.chat_id);
      else await checkConfirmation(message);
    } finally {
      sendLock.current = false;
      setSending(false);
    }
  };
  const opened = openChat?.model ? { model: openChat.model, effort: openChat.effort } : null;
  const choice: Choice | null = chatId ? opened : (newChoice ?? defaultChoice);
  const folder = chatId && openChat?.workspace ? chatId : null;
  // A new chat will have a folder; an older one without a folder takes no files.
  const takesFiles = !archived && !voiceMode && (!chatId || !!openChat?.workspace);
  // The latest reply's work marks the files it changed and refreshes the panel as it goes.
  const reply = [...messages].reverse().find((m) => m.role === "assistant");
  const work = (reply?.status === "pending" ? previews[reply.id]?.activity : reply?.activity) ?? [];
  const refresh = `${reply?.id}:${reply?.status}:${work.map((a) => a.state).join()}`;
  const openFile = (path: string) => {
    setMcpOpen(false);
    setFile(path);
    setFilesOpen(true);
  };

  return (
    <div className="app">
      <Sidebar
        chats={chats}
        codingDots={dots}
        currentId={chatId}
        sidebarRef={sidebarRef}
        persistent={persistentSidebar}
        open={sidebarOpen}
        collapsed={collapsed}
        onSelect={(id) => open(id)}
        onNew={() => open(null)}
        onArchive={(id) => void archive(id)}
        onPersonalize={() => setPersonalizing(true)}
        onConnections={() => setConnecting(true)}
        onClose={closeSidebar}
      />
      <main
        inert={!persistentSidebar && showMcp && mcpOpen}
        className={`main ${empty ? "empty" : ""} ${dropping ? "dropping" : ""}`}
        onDragOver={(e) => {
          if (!takesFiles || !e.dataTransfer.types.includes("Files")) return;
          e.preventDefault();
          setDropping(true);
        }}
        onDragLeave={(e) => {
          if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDropping(false);
        }}
        onDrop={(e) => {
          setDropping(false);
          if (!takesFiles || e.dataTransfer.files.length === 0) return;
          e.preventDefault();
          attach([...e.dataTransfer.files]);
        }}
      >
        <header className="topbar">
          <button
            ref={sidebarToggleRef}
            className="icon-button"
            onClick={(event) => {
              if (persistentSidebar) {
                // Safari need not focus a button on pointer activation. Move focus out
                // of the panel before hiding it, and leave it on the reopen control.
                event.currentTarget.focus();
                setSidebarCollapsed(!sidebarCollapsed);
                setSidebarOpen(false);
              } else {
                setSidebarOpen(true);
              }
            }}
            aria-label={persistentSidebar && !collapsed ? "Collapse sidebar" : "Open sidebar"}
            aria-expanded={persistentSidebar ? !collapsed : sidebarOpen}
            aria-controls="chat-sidebar"
            title={persistentSidebar && !collapsed ? "Collapse sidebar" : "Open sidebar"}
          >
            {persistentSidebar ? <SidebarIcon /> : <MenuIcon />}
          </button>
          <ModelPicker
            models={models}
            value={choice}
            disabled={running || archived || savingSettings || mcpView.blocked || (chatId !== null && !openChat)}
            onChange={(model, effort) => void chooseModel(model, effort)}
          />
          <span className="topbar-title">{chatId ? (title ?? "New chat") : ""}</span>
          {showMcp && (
            <button ref={mcpButton} className={`icon-button mcp-button ${mcpOpen ? "active" : ""}`}
              aria-expanded={mcpOpen} title="MCP servers for this chat"
              onClick={() => { setFilesOpen(false); setMcpOpen(!mcpOpen); }}>
              MCP {enabledServers.length}/{mcpServers.length}
            </button>
          )}
          {folder && (
            <button
              className={`icon-button ${filesOpen ? "active" : ""}`}
              onClick={() => { setMcpOpen(false); setFilesOpen(!filesOpen); }}
              aria-label="Files"
              aria-pressed={filesOpen}
              title="Files"
            >
              <FolderIcon />
            </button>
          )}
          <button className="icon-button mobile-only" onClick={() => open(null)} aria-label="New chat">
            <NewChatIcon />
          </button>
        </header>
        {showMcpDisclosure && (
          <div className="mcp-disclosure">
            <span id="mcp-disclosure" role="note"><strong>MCP is on.</strong> {disclosure}</span>
            <button className="icon-button" aria-label="Dismiss MCP notice" onClick={dismissMcp}>×</button>
          </div>
        )}
        {empty ? (
          <div className="welcome">
            <Logo size={76} />
            <h1>What can I help with?</h1>
          </div>
        ) : (
          <Thread
            chatId={chatId}
            messages={messages}
            previews={previews}
            fileUrl={(path) => (openChat?.workspace && chatId ? api.fileUrl(chatId, path) : api.imageUrl(path))}
            onOpenFile={folder ? openFile : undefined}
            onRetry={archived || settingsPending || mcpView.blocked ? undefined : retry}
            onSpeak={voice && !voiceMode && !mcpView.blocked ? speak : undefined}
            speaking={speaking}
            onCodingReplyViewed={viewCodingReply}
            confirmationDisabled={confirmationDisabled}
            confirmationAttempts={confirmationAttempts}
            onConfirmation={(message, value) => void answerConfirmation(message, value)}
            onCheckConfirmation={(message) => void checkConfirmation(message)}
            mcpConsent={archived ? emptyConsent : mcpView}
            onMcpDecision={(review, decision) => void consent.decide(review, decision)}
            onMcpRetry={(attempt) => void consent.retry(attempt)}
          />
        )}
        <div className="composer-dock">
          {draftChanged && (
            <div className="confirmation-review">
              <p role="status">The question changed. Review it before sending this answer.</p>
              <button type="button" disabled={sending || readyChat !== chatId} onClick={() => {
                draftBinding.current = captureBinding();
                typedAttempt.current = null;
                updateBinding();
                setNotice(null);
              }}>Review current question</button>
            </div>
          )}
          {notice && (
            <div className={`notice ${notice.tone}`} role={notice.tone === "error" ? "alert" : "status"}>
              <span>{notice.text}</span>
              <button onClick={() => setNotice(null)} aria-label="Dismiss">
                ×
              </button>
            </div>
          )}
          {archived ? (
            <p className="archived-note">
              This chat is archived. Continue it in a terminal with <code>reagent --resume {chatId}</code>
            </p>
          ) : voiceMode && nativeApp ? (
            <div className="voice-native" />
          ) : voiceMode ? (
            <Suspense fallback={<p className="voice-status voice-loading">Starting voice mode…</p>}>
              <Voice
              send={sendSpoken}
              onUtteranceStart={captureBinding}
              pending={pending}
              allowed={voiceAllowed}
              cancel={(id) => { if (current.current === id && voiceAllowed()) void api.cancel(id).catch(() => {}); }}
              searching={voiceReply !== null && previews[voiceReply]?.searching === true}
              onError={(text) => setNotice({ text, tone: "error" })}
              onClose={closeVoiceMode}
              />
            </Suspense>
          ) : (
            <Composer
              value={draft}
              running={running || sending}
              sendDisabled={settingsPending || mcpView.blocked}
              descriptionId={showMcpDisclosure ? "mcp-disclosure" : undefined}
              focusKey={chatId ?? "new"}
              onChange={changeDraft}
              onDictationStart={beginDictation}
              onDictating={setDictating}
              onSend={(text) => void send(text, false, { files: attached })}
              files={takesFiles ? attached : null}
              onAttach={attach}
              onRemove={(file) => setAttached((list) => list.filter((f) => f !== file))}
              onStop={() => void stop()}
              voice={voice}
              onVoiceMode={() => void startVoiceMode()}
              onError={(text) => setNotice({ text, tone: "error" })}
            />
          )}
          <p className="footnote">Covalent runs on re:agent. Replies can be wrong, so check what matters.</p>
        </div>
      </main>
      {showMcp && mcpOpen && (
        <McpServers servers={mcpServers} disabled={disabledServers} busy={mcpBusy} error={mcpError}
          onToggle={toggleMcp} onClose={() => {
            setMcpOpen(false);
            requestAnimationFrame(() => mcpButton.current?.focus());
          }} />
      )}
      {folder && filesOpen && (
        <Files
          chatId={folder}
          refresh={refresh}
          marked={touched(work)}
          selected={file}
          onSelect={setFile}
          onClose={() => setFilesOpen(false)}
        />
      )}
      {connecting && <Connections onClose={() => setConnecting(false)} />}
      {personalizing && <Personalization onClose={() => setPersonalizing(false)} />}
    </div>
  );
}
