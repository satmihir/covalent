import { StrictMode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { Session } from "./Session";
import { sessionPath } from "./sessionView";
import { WorkPage } from "./work/WorkPage";
import { JobPage } from "./work/JobPage";
import { interceptLinks, navigate, rememberChat, route } from "./work/navigate";
import { nativeNotifications } from "./nativeApp";
import { savePhone } from "./push";
import "./styles.css";

function Pages() {
  const [path, setPath] = useState(location.pathname);
  const page = route(path);
  const session = sessionPath(path);
  const chat = !session && (!page || page.page === "chat");
  const [hadChat, setHadChat] = useState(chat);
  const first = useRef(true);

  useEffect(() => {
    const onPop = () => {
      rememberChat(location.pathname);
      setPath(location.pathname);
      if (route(location.pathname)?.page === "chat") setHadChat(true);
    };
    addEventListener("popstate", onPop);
    const remove = interceptLinks();
    return () => { removeEventListener("popstate", onPop); remove(); };
  }, []);

  useLayoutEffect(() => {
    document.title = page?.page === "work" ? "Work · Covalent" : page?.page === "job" ? "Job · Covalent" : "Covalent";
    if (first.current) { first.current = false; return; }
    window.scrollTo(0, 0);
    const content = document.querySelector<HTMLElement>(chat ? ".app:not([hidden]) main" : "#route-content main");
    if (content) {
      if (!content.hasAttribute("tabindex")) content.setAttribute("tabindex", "-1");
      content.focus({ preventScroll: true });
    }
  }, [path, chat, page?.page]);

  return <>
    {(hadChat || chat) && <App active={chat} />}
    {!chat && <div id="route-content">
      {page?.page === "work" ? <WorkPage /> : page?.page === "job" && page.id ? <JobPage key={page.id} id={page.id} /> : session ? <Session id={session} /> : null}
    </div>}
  </>;
}

if (nativeNotifications) {
  // The app opens a tapped notification here, without loading the page again.
  (window as { covalentOpen?: (path: string) => void }).covalentOpen = (path) => {
    if (route(path)) navigate(path); else location.assign(path);
  };
  // iOS can change a phone's token, so Covalent is told the current one on every start.
  nativeNotifications.postMessage("state").then(savePhone).catch(() => {});
}

createRoot(document.getElementById("root")!).render(<StrictMode><Pages /></StrictMode>);
