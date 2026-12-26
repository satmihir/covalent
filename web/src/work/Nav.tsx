import { waitsForYou } from "../job";
import { useJobs } from "./jobs";
import { lastChat } from "./navigate";
import "./nav.css";

export function Nav({ current }: { current: "chat" | "work" }) {
  const { jobs } = useJobs();
  const count = jobs.filter(waitsForYou).length;
  return <nav className="work-nav" aria-label="Main navigation">
    <a href={lastChat()} aria-current={current === "chat" ? "page" : undefined}>Chat</a>
    <a href="/work" aria-current={current === "work" ? "page" : undefined}>Work{count > 0 && <> <span className="work-nav-badge">{count}</span></>}</a>
  </nav>;
}
