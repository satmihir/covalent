import { StrictMode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { Session } from "./Session";
import { sessionPath } from "./sessionView";
import { WorkPage } from "./work/WorkPage";
import { JobPage } from "./work/JobPage";
import { interceptLinks, rememberChat, route } from "./work/navigate";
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

createRoot(document.getElementById("root")!).render(<StrictMode><Pages /></StrictMode>);
