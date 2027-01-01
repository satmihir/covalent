import { useEffect, useRef, useState, type ReactNode } from "react";
import { describe } from "./api";

type Props = {
  action: "Delete" | "Fork";
  children: ReactNode;
  onConfirm: () => Promise<void>;
  onClose: () => void;
};

export function ChatDialog({ action, children, onConfirm, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => dialog.current?.showModal(), []);

  const confirm = async () => {
    setBusy(true);
    setError(null);
    try {
      await onConfirm();
      dialog.current?.close();
    } catch (e) {
      setError(describe(e));
      setBusy(false);
    }
  };

  return (
    <dialog ref={dialog} className="personalization" aria-label={action === "Delete" ? "Delete chat" : "Fork from here"}
      onCancel={(event) => { if (busy) event.preventDefault(); }} onClose={onClose}>
      {children}
      {error && (
        <p className="personalization-error" role="alert">
          {error}
        </p>
      )}
      <div className="personalization-actions">
        <button type="button" autoFocus disabled={busy} onClick={() => dialog.current?.close()}>
          Cancel
        </button>
        <button type="button" className={action === "Delete" ? "danger" : "primary"} disabled={busy} onClick={() => void confirm()}>
          {action}
        </button>
      </div>
    </dialog>
  );
}
