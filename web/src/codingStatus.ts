import type { CodingStatus } from "./api";

export type CodingDot = "active" | "unread" | "idle";
export const CODING_READ_PREFIX = "covalent.coding-reply-read.";

type StorageAccess = () => Pick<Storage, "getItem" | "setItem">;

/** Read receipts belong to this browser, not the assistant's notice queue. A separate key per
 * completion lets two tabs record different replies without overwriting one another. */
export function codingReads(storage: StorageAccess) {
  const viewed = new Set<string>();
  return {
    has(id: string): boolean {
      if (viewed.has(id)) return true;
      try {
        return storage().getItem(CODING_READ_PREFIX + id) === "1";
      } catch {
        return false;
      }
    },
    record(id: string): void {
      viewed.add(id);
      try {
        storage().setItem(CODING_READ_PREFIX + id, "1");
      } catch {
        // Private or restricted storage still lets the current page remember the view.
      }
    },
  };
}

export function codingDots(status: CodingStatus, read: (id: string) => boolean): ReadonlyMap<string, CodingDot> {
  const dots = new Map<string, CodingDot>();
  for (const [id, chat] of Object.entries(status)) {
    if (chat.active) dots.set(id, "active");
    else if (chat.reply_ids.some((reply) => !read(reply))) dots.set(id, "unread");
    // Snapshot membership means this thread has had a coding session, even without a reply.
    else dots.set(id, "idle");
  }
  return dots;
}

/** The event stream invalidates the snapshot. Coalesce bursts and don't publish a response if
 * another invalidation arrived while it was in flight. */
export function codingStatusRefresh(load: () => Promise<CodingStatus>, show: (status: CodingStatus) => void) {
  let busy = false;
  let dirty = false;
  return async () => {
    dirty = true;
    if (busy) return;
    busy = true;
    try {
      while (dirty) {
        dirty = false;
        const status = await load().catch(() => null);
        if (status && !dirty) show(status);
      }
    } finally {
      busy = false;
    }
  };
}
