import type { Items, Item } from "../api";
import "./Lists.css";

const states: { state: Item["state"]; title: string; mark: string }[] = [
  { state: "todo", title: "To do", mark: "○" },
  { state: "doing", title: "Doing", mark: "◐" },
  { state: "stuck", title: "Stuck", mark: "!" },
  { state: "done", title: "Done", mark: "✓" },
];

export function Lists({ items }: { items?: Items[] }) {
  if (!items?.length) return null;
  return <div className="jobpage-lists">{items.map((list, index) => <section className="jobpage-list" key={`${list.title}-${index}`}>
    <h2 dir="auto">{list.title}</h2>
    {list.rows.length === 0 ? <p>Nothing here yet.</p> : <div className="jobpage-list-columns">
      {states.map(({ state, title, mark }) => {
        const rows = list.rows.filter(row => row.state === state);
        if (!rows.length) return null;
        return <div className="jobpage-list-column" key={state}>
          <h3>{title}</h3>
          <ul>{rows.map((row, i) => <li key={i}><span className={`jobpage-list-mark jobpage-list-${state}`} aria-hidden="true">{mark}</span><div dir="auto"><span className="jobpage-list-state">{title}: </span>{row.text}{row.detail != null && <div className="jobpage-list-detail" dir="auto">{row.detail}</div>}</div></li>)}</ul>
        </div>;
      })}
    </div>}
  </section>)}</div>;
}
