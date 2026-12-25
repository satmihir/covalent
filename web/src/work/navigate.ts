/** Client routes that share a document. Session and other URLs retain normal navigation. */
export function route(path: string): { page: "chat" | "work" | "job"; id?: string } | null {
  if (path === "/" || path === "/incognito" || /^\/c\/[0-9a-f]{16}$/.test(path)) return { page: "chat" };
  if (path === "/work") return { page: "work" };
  const job = /^\/j\/([^/]+)$/.exec(path);
  if (!job) return null;
  try { return { page: "job", id: decodeURIComponent(job[1]) }; } catch { return null; }
}

let chatPath = typeof location !== "undefined" && route(location.pathname)?.page === "chat" ? location.pathname : "/";
export function rememberChat(path: string) {
  if (route(path)?.page === "chat") chatPath = path;
}
export function lastChat(): string { return chatPath; }

/** Dispatch popstate as well as updating the URL: existing code uses that event too. */
export function navigate(path: string) {
  history.pushState(null, "", path);
  window.dispatchEvent(new PopStateEvent("popstate"));
}

/** Install once on the document, leaving modified and non-client links to the browser. */
export function interceptLinks(): () => void {
  const click = (event: MouseEvent) => {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const target = event.target;
    if (!(target instanceof Element)) return;
    const link = target.closest("a[href]");
    if (!(link instanceof HTMLAnchorElement) || link.hasAttribute("target") || link.hasAttribute("download")) return;
    const url = new URL(link.href, location.href);
    if (url.origin !== location.origin || !route(url.pathname)) return;
    event.preventDefault();
    // A Chat link from elsewhere returns to the chat most recently visited.
    const path = url.pathname === "/" && route(location.pathname)?.page !== "chat" ? lastChat() : url.pathname;
    navigate(path + url.search + url.hash);
  };
  document.addEventListener("click", click);
  return () => document.removeEventListener("click", click);
}
