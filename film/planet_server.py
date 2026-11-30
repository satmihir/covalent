#!/usr/bin/env python3
"""Serves the planet the film's coding sessions are building, hands out its plots, and
shows the wall that watches them.

Usage: planet_server.py AREA [PORT]

AREA is where Covalent keeps the repository's sessions, one folder per session, such as
~/.covalent/worktrees/satmihir/tellurium. Run this on the machine Covalent runs on, on the
port the planet's AGENTS.md names (8765), because the sessions talk to it.

The planet has eight plots. A session takes one by asking /__claim?session=NAME, with the
name of its own branch, and is answered with the plot's number; asking again gives the same
number. Who holds which plot is kept in ~/.local/state/tellurium/plots.json, and a plot is
free again once its session's folder is gone.

The page served is the globe session's own, except that /regions/N/ comes from the session
holding plot N. So each plot shows as it is built, before any branch is merged, and a
session can look at its own work here without serving it.

/__film is the page to record. It shows the planet alone until the first plot is taken,
then a wall: the planet in the middle and the eight plots around it, each named for its
session and the model it runs on. Click a tile's name to fill the window with it, and again
to go back. Press h to hide the names. Nothing is written into AREA.
"""
import glob
import http.server
import json
import os
import re
import sys
import threading
import time
import urllib.parse

SHELL = "globe"
PLOTS = 8
STATE = os.path.expanduser("~/.local/state/tellurium/plots.json")
WEB_FILES = (".html", ".js", ".mjs", ".css", ".json", ".glsl")
SKIPPED_FOLDERS = ("tests", "node_modules")


def cells():
    """Names the wall's tiles in reading order, three to a row: the plots around the planet."""
    return ["1", "2", "3", "4", "planet", "5", "6", "7", "8"]


FILM_PAGE = """<!doctype html>
<meta charset="utf-8">
<title>tellurium</title>
<style>
  html, body { margin: 0; height: 100%; background: #18181b; overflow: hidden;
    font: 500 max(13px, .95vw) ui-monospace, Menlo, monospace; color: #8b8794; }
  #wall { height: 100%; display: grid; grid-template: repeat(3, 1fr) / repeat(3, 1fr); }
  .tile { position: relative; overflow: hidden; box-shadow: inset 0 0 0 1px #27272a; }
  .tile iframe { position: absolute; inset: 0; width: 100%; height: 100%; border: 0;
    display: none; background: #18181b; }
  .tile.live iframe { display: block; }
  .tile .idle { position: absolute; inset: 0; display: grid; place-items: center; }
  .tile.live .idle { display: none; }
  .tile .name { position: absolute; left: 12px; bottom: 12px; padding: 5px 11px;
    border-radius: 8px; background: rgba(24, 24, 27, .78); cursor: pointer;
    display: flex; align-items: center; gap: 9px; white-space: nowrap; }
  .tile .name b { color: #e9e1fb; font-weight: 600; }
  .dot { width: 9px; height: 9px; border-radius: 50%; background: #3f3f46; flex: none; }
  .tile.quiet .dot { background: #e9e1fb; }
  .tile.writing .dot { background: #8f6cf5; box-shadow: 0 0 8px #8f6cf5; }
  .tile.full { grid-area: 1 / 1 / -1 / -1; }
  body.solo .tile:not(.full) { display: none; }
  body.bare .name { display: none; }
</style>
<div id="wall"></div>
<script>
  const CELLS = __CELLS__;
  const wall = document.getElementById("wall");
  const tiles = {};
  // pinned is the tile the viewer chose to fill the window, "wall" for the wall, or null
  // to follow the build: the planet alone until a plot is taken, then the wall.
  let pinned = null, anyPlot = false;

  function toggleNames(event) {
    if (event.key === "h") document.body.classList.toggle("bare");
  }
  addEventListener("keydown", toggleNames);

  for (const name of CELLS) {
    const tile = document.createElement("div");
    tile.className = "tile";
    tile.innerHTML = "<iframe></iframe><div class=idle></div>" +
      "<div class=name><span class=dot></span><b></b><span class=runs></span></div>";
    tile.querySelector(".name").onclick = () => {
      pinned = tile.classList.contains("full") ? "wall" : name;
      arrange();
    };
    // Keys pressed inside a tile go to its page, so each page is listened to as well.
    const frame = tile.querySelector("iframe");
    frame.onload = () => frame.contentWindow.addEventListener("keydown", toggleNames);
    wall.append(tile);
    tiles[name] = { tile, frame, seen: "", pending: 0 };
  }

  function arrange() {
    const full = pinned ?? (anyPlot ? "wall" : "planet");
    document.body.classList.toggle("solo", full !== "wall");
    for (const name of CELLS) tiles[name].tile.classList.toggle("full", name === full);
  }

  async function poll() {
    let stamp;
    try {
      stamp = await (await fetch("/__stamp", { cache: "no-store" })).json();
    } catch (error) {
      return;
    }
    anyPlot = Object.values(stamp.plots).some((plot) => plot.session);
    arrange();
    const all = JSON.stringify([stamp.globe, stamp.plots]);
    for (const name of CELLS) {
      const { tile, frame } = tiles[name];
      const work = name === "planet" ? stamp.globe : stamp.plots[name];
      const writing = work.count && stamp.now - work.latest < 15;
      tile.classList.toggle("writing", Boolean(work.session && writing));
      tile.classList.toggle("quiet", Boolean(work.session && !writing));
      tile.querySelector("b").textContent =
        name === "planet" ? "tellurium" : work.session ? name + " " + work.session : name;
      tile.querySelector(".runs").textContent = work.session ? work.runs_on : "open";
      const shown = stamp.page && Boolean(work.session);
      tile.classList.toggle("live", shown);
      tile.querySelector(".idle").textContent = stamp.page ? "open" : "waiting for the globe";
      if (!shown) continue;
      // A plot's tile shows that plot alone, so it reloads only for its own files.
      const key = name === "planet" ? all : JSON.stringify([stamp.globe, work]);
      if (key === tiles[name].seen) continue;
      tiles[name].seen = key;
      clearTimeout(tiles[name].pending);
      const query = name === "planet" ? "" : "only=" + name + "&look=" + name + "&";
      tiles[name].pending = setTimeout(() => { frame.src = "/?" + query + "film=" + Date.now(); }, 600);
    }
  }
  setInterval(poll, 500);

  // The cut needs to know where this window's page sits on the recorded screen.
  function reportStage() {
    const top = screenY + outerHeight - innerHeight;
    const stage = [screenX / screen.width, top / screen.height,
      innerWidth / screen.width, innerHeight / screen.height];
    fetch("/__stage?at=" + stage.map((part) => part.toFixed(4)).join(","));
  }
  addEventListener("resize", reportStage);
  setTimeout(reportStage, 1000);
</script>
"""


def stamp(folder):
    """Counts the folder's web files and finds the newest change among them."""
    count, latest = 0, 0.0
    for root, folders, files in os.walk(folder):
        folders[:] = [f for f in folders if not f.startswith(".") and f not in SKIPPED_FOLDERS]
        for name in files:
            if name.endswith(WEB_FILES):
                count += 1
                latest = max(latest, os.stat(os.path.join(root, name)).st_mtime)
    return {"count": count, "latest": latest}


def head(path, size):
    """Reads the start of a file as text, or nothing if it cannot be read."""
    try:
        with open(path, encoding="utf-8", errors="replace") as file:
            return file.read(size)
    except OSError:
        return ""


def runs_on(worktree, checkpoints):
    """Finds the model a session runs on, from what its own agent has saved about itself.

    checkpoints remembers each re:agent checkpoint already read, by its path.
    """
    # re:agent saves a checkpoint that opens with its model, effort and folder.
    for path in glob.glob(os.path.expanduser("~/.cache/reagent/sessions/*/checkpoint.json")):
        if path in checkpoints:
            continue
        saved = head(path, 4096)
        launch = re.search(r'"launch":"([^"]*)"', saved)
        if launch:
            found = (re.search(r'"model":"([^"]*)"', saved), re.search(r'"effort":"([^"]*)"', saved))
            checkpoints[path] = (launch.group(1), " ".join(part.group(1) for part in found if part))
    for launch, model in checkpoints.values():
        if launch == worktree:
            return model
    # Claude Code keeps a transcript per folder, whose replies name their model.
    transcripts = os.path.expanduser("~/.claude/projects/" + re.sub(r"[^A-Za-z0-9]", "-", worktree))
    for path in sorted(glob.glob(transcripts + "/*.jsonl"), key=os.path.getmtime, reverse=True):
        model = re.search(r'"model":"(claude[^"]*)"', head(path, 400_000))
        if model:
            return model.group(1) + " in Claude Code"
    return ""


class Planet:
    """Planet is the sessions' folder and the record of who holds which plot."""

    def __init__(self, area):
        self.area = area
        self.lock = threading.Lock()
        self.models = {}
        self.checkpoints = {}

    def holders(self):
        """Reads who holds each plot, leaving out sessions whose folders are gone."""
        try:
            with open(STATE, encoding="utf-8") as file:
                held = json.load(file)
        except FileNotFoundError:
            return {}
        return {plot: name for plot, name in held.items() if os.path.isdir(os.path.join(self.area, name))}

    def claim(self, session):
        """Gives a session its plot's number: the one it holds, or the lowest free one."""
        if session == SHELL or not re.fullmatch(r"[a-z0-9-]{1,40}", session):
            return 400, f"{session!r} is not the name of a session that can hold a plot"
        if not os.path.isdir(os.path.join(self.area, session)):
            return 404, f"no session named {session} is working in this repository"
        with self.lock:
            held = self.holders()
            for plot, name in held.items():
                if name == session:
                    return 200, plot
            free = [str(plot) for plot in range(1, PLOTS + 1) if str(plot) not in held]
            if not free:
                return 409, "every plot is taken"
            held[free[0]] = session
            os.makedirs(os.path.dirname(STATE), exist_ok=True)
            with open(STATE, "w", encoding="utf-8") as file:
                json.dump(held, file, indent=1)
            return 200, free[0]

    def model(self, session):
        """Names the model a session runs on, looked for until its agent has saved it."""
        if not self.models.get(session):
            self.models[session] = runs_on(os.path.join(self.area, session), self.checkpoints)
        return self.models[session]

    def stamps(self):
        """Describes the globe's files and each plot's: who holds it, on what model, and its files."""
        globe = os.path.join(self.area, SHELL)
        started = os.path.isdir(globe)
        held = self.holders()
        plots = {}
        for plot in map(str, range(1, PLOTS + 1)):
            session = held.get(plot)
            folder = os.path.join(self.area, session or SHELL, "regions", plot)
            plots[plot] = {**stamp(folder), "session": session, "runs_on": self.model(session) if session else ""}
        return {
            "globe": {**stamp(globe), "session": SHELL if started else None,
                      "runs_on": self.model(SHELL) if started else ""},
            "plots": plots,
            "page": os.path.exists(os.path.join(globe, "index.html")),
            # The page compares times with this clock, which may not agree with the browser's.
            "now": time.time(),
        }


class Handler(http.server.SimpleHTTPRequestHandler):
    planet = None
    stage = ""

    def do_GET(self):
        url = urllib.parse.urlsplit(self.path)
        query = urllib.parse.parse_qs(url.query)
        if url.path == "/__film":
            page = FILM_PAGE.replace("__CELLS__", json.dumps(cells()))
            return self.reply(200, "text/html; charset=utf-8", page)
        if url.path == "/__stamp":
            return self.reply(200, "application/json", json.dumps(self.planet.stamps()))
        if url.path == "/__claim":
            status, answer = self.planet.claim(query.get("session", [""])[0])
            return self.reply(status, "text/plain; charset=utf-8", answer + "\n")
        if url.path == "/__stage":
            at = query.get("at", [""])[0]
            if at != Handler.stage:
                Handler.stage = at
                print(f'the page is at "stage": [{at.replace(",", ", ")}] of the screen (for the plan)', flush=True)
            return self.reply(200, "text/plain", "")
        return super().do_GET()

    def translate_path(self, path):
        # A plot's files come from the session that holds it.
        parts = urllib.parse.urlsplit(path).path.split("/")
        owner = SHELL
        if len(parts) > 3 and parts[1] == "regions":
            owner = self.planet.holders().get(parts[2], SHELL)
        self.directory = os.path.join(self.planet.area, owner)
        return super().translate_path(path)

    def reply(self, status, content_type, body):
        body = body.encode()
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def end_headers(self):
        # A cached module would hide a file an agent has just rewritten.
        self.send_header("Cache-Control", "no-store")
        super().end_headers()

    def log_message(self, *args):
        pass


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    Handler.planet = Planet(os.path.abspath(os.path.expanduser(sys.argv[1])))
    port = int(sys.argv[2]) if len(sys.argv) > 2 else 8765
    with http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler) as server:
        print(f"serving {Handler.planet.area} at http://127.0.0.1:{port}/__film", flush=True)
        server.serve_forever()


if __name__ == "__main__":
    main()
