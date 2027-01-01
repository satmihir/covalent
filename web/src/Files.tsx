import { useEffect, useState } from "react";
import { api, describe, type FolderFile, type Listing } from "./api";
import { decode, folderPath, kind, LARGEST_TEXT, size } from "./fileView";
import { BackIcon, CloseIcon, DownloadIcon } from "./icons";

type Props = {
  chatId: string;
  workspace: string | null;
  /** refresh changes whenever a reply may have changed the folder. */
  refresh: string;
  /** marked lists the files the latest reply created or changed. */
  marked: string[];
  /** selected is the file being viewed, or null for the list. */
  selected: string | null;
  onSelect: (path: string | null) => void;
  onClose: () => void;
};

/** Files lists a chat's folder beside the thread and shows one file at a time. */
export function Files({ chatId, workspace, refresh, marked, selected, onSelect, onClose }: Props) {
  const [listing, setListing] = useState<Listing | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    api.files(chatId).then(
      (next) => {
        if (!live) return;
        setListing(next);
        setError(null);
      },
      (failure) => live && setError(describe(failure)),
    );
    return () => {
      live = false;
    };
  }, [chatId, refresh]);

  const relative = selected ? folderPath(selected, workspace) : null;
  const file = relative ? listing?.files.find((f) => f.path === relative) : undefined;
  const name = selected?.split("/").pop() ?? "Files";
  return (
    <aside className="files" aria-label="Files">
      <div className="files-head">
        {selected && (
          <button className="icon-button" onClick={() => onSelect(null)} aria-label="Back to files" title="Back">
            <BackIcon />
          </button>
        )}
        <span className="files-title" title={selected ?? undefined}>
          {name}
        </span>
        {file && (
          <a className="icon-button" href={api.fileUrl(chatId, file.path)} download={name} aria-label="Download" title="Download">
            <DownloadIcon />
          </a>
        )}
        <button className="icon-button" onClick={onClose} aria-label="Close files" title="Close">
          <CloseIcon />
        </button>
      </div>
      {error ? (
        <p className="files-note">{error}</p>
      ) : !listing ? null : selected ? (
        file ? (
          <Viewer chatId={chatId} file={file} />
        ) : relative && listing.more ? (
          <UnlistedFile key={`${chatId}:${relative}:${refresh}`} chatId={chatId} path={relative} />
        ) : (
          <p className="files-note">This file is no longer in the folder.</p>
        )
      ) : listing.files.length === 0 ? (
        <p className="files-note">No files yet. Ask for one and it will appear here.</p>
      ) : (
        <ul className="file-list">
          {listing.files.map((f) => (
            <li key={f.path}>
              <button onClick={() => onSelect(f.path)}>
                <span className="file-path">{f.path}</span>
                {marked.includes(f.path) && <span className="file-mark" title="Changed by the latest reply" />}
                <span className="file-size">{size(f.size)}</span>
              </button>
            </li>
          ))}
          {listing.more && <li className="files-note">Only the first {listing.files.length} files are listed.</li>}
        </ul>
      )}
    </aside>
  );
}

/** A truncated listing cannot establish that an unlisted path is gone. Ask for that file,
 *  without downloading a large body merely to find its size. */
function UnlistedFile({ chatId, path }: { chatId: string; path: string }) {
  const [attempt, setAttempt] = useState(0);
  const [result, setResult] = useState<"loading" | "missing" | "error" | { size: number | null }>("loading");
  const url = api.fileUrl(chatId, path);
  useEffect(() => {
    const controller = new AbortController();
    let live = true;
    setResult("loading");
    void (async () => {
      try {
        const response = await fetch(url, { signal: controller.signal });
        if (response.status === 404) { if (live) setResult("missing"); return; }
        if (!response.ok) throw new Error("File request failed");
        const header = response.headers.get("content-length");
        let length: number | null = header !== null && /^\d+$/.test(header) ? Number(header) : null;
        if (length !== null && !Number.isSafeInteger(length)) length = null;
        if (length === null) {
          // A proxy may omit Content-Length. Count only up to the preview limit, never
          // buffer an unbounded body. A larger unknown-size file remains downloadable.
          const reader = response.body?.getReader();
          let total = 0;
          if (reader) {
            while (true) {
              const chunk = await reader.read();
              if (chunk.done) break;
              total += chunk.value.byteLength;
              if (total > LARGEST_TEXT) { total = -1; break; }
            }
          }
          length = total < 0 ? null : total;
        }
        if (live) setResult({ size: length });
        controller.abort();
      } catch {
        if (live) setResult("error");
      }
    })();
    return () => { live = false; controller.abort(); };
  }, [url, attempt]);

  if (result === "loading") return null;
  if (result === "missing") return <p className="files-note">This file is no longer in the folder.</p>;
  if (result === "error") return <div className="file-view other">
    <p role="alert">Could not load this file. Check your connection and try again.</p>
    <button className="file-download" type="button" onClick={() => setAttempt((n) => n + 1)}>Retry</button>
  </div>;
  const file = { path, size: result.size ?? LARGEST_TEXT + 1, modified_at_ms: 0 };
  if (result.size === null && kind(path, file.size) !== "picture") return <div className="file-view other">
    <p>This file is too large to show here.</p>
    <a className="file-download" href={url} download={path.split("/").pop()}><DownloadIcon /> Download</a>
  </div>;
  return <>
    <a className="file-download" href={url} download={path.split("/").pop()}><DownloadIcon /> Download</a>
    <Viewer chatId={chatId} file={file} showDownload={false} />
  </>;
}

/** Viewer shows a picture as itself, a small text file as plain text, and anything else as a
 *  name and size to download. It reloads when the file changes. */
function Viewer({ chatId, file, showDownload = true }: { chatId: string; file: FolderFile; showDownload?: boolean }) {
  const url = `${api.fileUrl(chatId, file.path)}?v=${file.modified_at_ms}`;
  const shown = kind(file.path, file.size);
  const [text, setText] = useState<string | null | undefined>(undefined);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    if (shown !== "text") return;
    let live = true;
    setText(undefined);
    setFailed(false);
    fetch(url)
      .then((response) => (response.ok ? response.arrayBuffer() : Promise.reject()))
      .then((bytes) => live && setText(decode(bytes)))
      .catch(() => live && setFailed(true));
    return () => {
      live = false;
    };
  }, [url, shown, attempt]);

  if (shown === "picture") {
    return (
      <div className="file-view picture">
        <img src={url} alt={file.path} />
      </div>
    );
  }
  if (shown === "text" && failed) {
    return (
      <div className="file-view other">
        <p role="alert">Could not load this file. Check your connection and try again.</p>
        <button className="file-download" type="button" onClick={() => setAttempt((n) => n + 1)}>Retry</button>
      </div>
    );
  }
  if (shown === "text" && text === undefined) return null;
  if (shown === "text" && text !== null) {
    return <pre className="file-view text">{text}</pre>;
  }
  return (
    <div className="file-view other">
      <p>
        {file.path.toLowerCase().endsWith(".pdf") ? "PDF document." : shown === "text" ? "This file is not text." : "This file is too large to show here."} {size(file.size)}.
      </p>
      {showDownload && <a className="file-download" href={url} download={file.path.split("/").pop()}>
        <DownloadIcon /> Download
      </a>}
    </div>
  );
}
