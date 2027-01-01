import type { Action } from "./api.ts";

/** LARGEST_TEXT is the biggest file the panel shows as text; larger ones are downloads. */
export const LARGEST_TEXT = 1024 * 1024;

const PICTURES = ["png", "jpg", "jpeg", "webp", "gif", "bmp"];

/** Kind says how the panel shows a file: as a picture, as text it still has to decode, or
 *  only as a download. The server serves exactly these pictures inline. */
export function kind(path: string, size: number): "picture" | "text" | "download" {
  const extension = path.split(".").pop()?.toLowerCase() ?? "";
  if (path.includes(".") && PICTURES.includes(extension)) return "picture";
  if (path.toLowerCase().endsWith(".pdf")) return "download";
  return size <= LARGEST_TEXT ? "text" : "download";
}

/** Decode reads a file as UTF-8 text, or returns null for one that is not text. */
export function decode(bytes: ArrayBuffer): string | null {
  try {
    const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
    return text.includes("\u0000") ? null : text;
  } catch {
    return null;
  }
}

/** Size writes a byte count the way a file list does. */
export function size(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const units = ["KB", "MB", "GB"];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value < 10 ? value.toFixed(1) : Math.round(value)} ${units[unit]}`;
}

/** Normalize an activity path without ever resolving outside this chat's folder. */
export function folderPath(path: string, workspace?: string | null): string | null {
  if (path.startsWith("/")) {
    if (!workspace || workspace === "." || workspace === ".." || workspace.includes("/")) return null;
    const absolute = path.split("/");
    // A data directory can itself be under a directory named workspaces. Do not skip
    // over another chat's workspace ID in order to match a nested lookalike.
    const root = absolute.findIndex((part, i) => part === "workspaces" &&
      (absolute[i + 1] === workspace || /^[0-9a-f]{16}$/.test(absolute[i + 1] ?? "")));
    if (root < 0 || absolute[root + 1] !== workspace || absolute.slice(0, root).includes("..")) return null;
    path = absolute.slice(root + 2).join("/");
  }
  const parts: string[] = [];
  for (const part of path.split("/")) {
    if (!part || part === ".") continue;
    if (part === "..") {
      if (!parts.length) return null;
      parts.pop();
    } else parts.push(part);
  }
  return parts.length ? parts.join("/") : null;
}

/** Touched lists the files a reply created or changed, in the order it first touched them. */
export function touched(activity: Action[], workspace?: string | null): string[] {
  const writers = ["write_file", "edit_file", "generate_image", "render_pdf_page"];
  const paths = activity
    .filter((a) => writers.includes(a.tool))
    .flatMap((a) => a.targets?.length ? a.targets : a.state === "done" && a.target ? [a.target] : [])
    .map((path) => folderPath(path, workspace))
    .filter((path): path is string => path !== null);
  return [...new Set(paths)];
}
