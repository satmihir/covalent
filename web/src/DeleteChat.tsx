import { useEffect, useRef, useState } from "react";
import { describe } from "./api";

type Props = {
  title: string;
  /** onDelete erases the chat, and fails when it cannot be. */
  onDelete: () => Promise<void>;
  onClose: () => void;
};

/** DeleteChat asks before a chat is erased, as nothing brings it back. */
export function DeleteChat({ title, onDelete, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => dialog.current?.showModal(), []);

  const confirm = async () => {
    setBusy(true);
    setError(null);
    try {
      await onDelete();
      dialog.current?.close();
    } catch (e) {
      setError(describe(e));
      setBusy(false);
    }
  };

  return (
    <dialog ref={dialog} className="personalization" aria-label="Delete chat" onClose={onClose}>
      <h2>Delete this chat?</h2>
      <p>
        “{title}” will be erased with its messages and the files in its folder, and other chats will no longer find it. This cannot be
        undone.
      </p>
      <p className="personalization-hint">Facts it saved to Memory stay until you delete them there. Code from its coding sessions stays too.</p>
      {error && (
        <p className="personalization-error" role="alert">
          {error}
        </p>
      )}
      <div className="personalization-actions">
        <button type="button" autoFocus disabled={busy} onClick={() => dialog.current?.close()}>
          Cancel
        </button>
        <button type="button" className="danger" disabled={busy} onClick={() => void confirm()}>
          Delete
        </button>
      </div>
    </dialog>
  );
}
