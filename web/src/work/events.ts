import type { ServerEvent } from "../api";

type Listener = { open?: () => void; event: (event: ServerEvent) => void; error?: () => void };
const listeners = new Set<Listener>();
let source: EventSource | null = null;
let opened = false;

/** Share one connection, including across the chat and work views. */
export function listen(listener: Listener): () => void {
  listeners.add(listener);
  if (!source) {
    source = new EventSource("/api/events");
    source.onopen = () => { opened = true; for (const l of [...listeners]) l.open?.(); };
    source.onerror = () => { opened = false; for (const l of [...listeners]) l.error?.(); };
    source.onmessage = (message) => {
      let event: ServerEvent;
      try { event = JSON.parse(message.data) as ServerEvent; } catch { return; }
      for (const l of [...listeners]) l.event(event);
    };
  } else if (opened) listener.open?.();
  return () => {
    listeners.delete(listener);
    if (!listeners.size && source) { source.close(); source = null; opened = false; }
  };
}
