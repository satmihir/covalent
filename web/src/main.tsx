import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { Session } from "./Session";
import { sessionPath } from "./sessionView";
import "./styles.css";

const session = sessionPath(location.pathname);

createRoot(document.getElementById("root")!).render(
  <StrictMode>{session ? <Session id={session} /> : <App />}</StrictMode>,
);
