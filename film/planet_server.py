#!/usr/bin/env python3
"""Serves the planet the film's coding sessions are building, and the wall that watches it.

Usage: planet_server.py AREA [PORT]

AREA is where Covalent keeps the repository's sessions, one folder per session, such as
~/.covalent/worktrees/satmihir/tellurium. Run this on the machine Covalent runs on.

The page served is the globe session's own, except that /regions/NAME/ comes from the
session named NAME once that session has started. So each region shows as it is written,
before any branch is merged.

/__film is the page to record. It shows the planet alone until the first region session
starts, then a wall: one tile per region, the whole planet in the middle, and the state of
every session. Click a tile's name to fill the window with it, and again to go back.
Press h to hide the names. Nothing is written into AREA.
"""
import http.server
import json
import os
import sys
import time
import urllib.parse

SHELL = "globe"
REGIONS = ("ice", "desert", "rainforest", "city", "reef", "volcano")
WEB_FILES = (".html", ".js", ".mjs", ".css", ".json", ".glsl")
SKIPPED_FOLDERS = ("tests", "node_modules")


def cells():
    """Names the wall's tiles in reading order, three to a row; the last two cells hold the status."""
    return [*REGIONS[:4], "planet", *REGIONS[4:]]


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
    border-radius: 8px; background: rgba(24, 24, 27, .78); color: #e9e1fb; cursor: pointer; }
  .tile.full { grid-area: 1 / 1 / -1 / -1; }
  body.solo .tile:not(.full), body.solo #status { display: none; }
  body.bare .name { display: none; }
  #status { grid-column: span 2; padding: 22px 28px; box-sizing: border-box;
    display: grid; grid-template-columns: 1fr 1fr; gap: 6px 28px; align-content: center;
    box-shadow: inset 0 0 0 1px #27272a; }
  #status h1 { grid-column: span 2; margin: 0 0 8px; font: 700 1.8vw ui-monospace, Menlo, monospace;
    color: #8f6cf5; display: flex; justify-content: space-between; }
  #status h1 span { color: #e9e1fb; font-weight: 500; }
  .row { display: flex; align-items: center; gap: 10px; white-space: nowrap; }
  .dot { width: 9px; height: 9px; border-radius: 50%; background: #3f3f46; flex: none; }
  .row.quiet .dot { background: #e9e1fb; }
  .row.writing .dot { background: #8f6cf5; box-shadow: 0 0 8px #8f6cf5; }
  .row b { color: #e9e1fb; font-weight: 500; min-width: 12ch; }
</style>
<div id="wall"></div>
<script>
  const SHELL = __SHELL__, REGIONS = __REGIONS__, CELLS = __CELLS__;
  const wall = document.getElementById("wall");
  const tiles = {}, rows = {};
  // pinned is the tile the viewer chose to fill the window, "wall" for the wall, or null
  // to follow the build: the planet alone until a region starts, then the wall.
  let pinned = null, anyRegion = false;

  function toggleNames(event) {
    if (event.key === "h") document.body.classList.toggle("bare");
  }
  addEventListener("keydown", toggleNames);

  for (const name of CELLS) {
    const tile = document.createElement("div");
    tile.className = "tile";
    tile.innerHTML = "<iframe></iframe><div class=idle></div><div class=name></div>";
    tile.querySelector(".name").textContent = name === "planet" ? "tellurium" : name;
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
  const status = document.createElement("div");
  status.id = "status";
  status.innerHTML = "<h1>tellurium <span id=clock></span></h1>";
  for (const name of [SHELL, ...REGIONS]) {
    const row = document.createElement("div");
    row.className = "row";
    row.innerHTML = "<span class=dot></span><b></b><span class=state></span>";
    row.querySelector("b").textContent = name;
    status.append(row);
    rows[name] = row;
  }
  wall.append(status);

  function arrange() {
    const full = pinned ?? (anyRegion ? "wall" : "planet");
    document.body.classList.toggle("solo", full !== "wall");
    for (const name of CELLS) tiles[name].tile.classList.toggle("full", name === full);
  }

  function describe(row, session, now) {
    const writing = session.count && now - session.latest < 15;
    row.className = "row " + (!session.started ? "" : writing ? "writing" : "quiet");
    const files = session.count + (session.count === 1 ? " file" : " files");
    row.querySelector(".state").textContent =
      !session.started ? "not started" : writing ? files + ", writing" : files;
  }

  async function poll() {
    let stamp;
    try {
      stamp = await (await fetch("/__stamp", { cache: "no-store" })).json();
    } catch (error) {
      return;
    }
    const globe = stamp.sessions[SHELL];
    anyRegion = REGIONS.some((name) => stamp.sessions[name].started);
    arrange();
    for (const name of [SHELL, ...REGIONS]) describe(rows[name], stamp.sessions[name], stamp.now);
    const all = JSON.stringify(stamp.sessions);
    for (const name of CELLS) {
      const { tile, frame } = tiles[name];
      const session = stamp.sessions[name];
      const shown = stamp.page && (name === "planet" || session.started);
      tile.classList.toggle("live", shown);
      tile.querySelector(".idle").textContent =
        !stamp.page ? "waiting for the globe" : "not started";
      if (!shown) continue;
      // A region's tile shows that region alone, so it reloads only for its own files.
      const key = name === "planet" ? all : JSON.stringify([globe, session]);
      if (key === tiles[name].seen) continue;
      tiles[name].seen = key;
      clearTimeout(tiles[name].pending);
      const query = name === "planet" ? "" : "only=" + name + "&look=" + name + "&";
      tiles[name].pending = setTimeout(() => { frame.src = "/?" + query + "film=" + Date.now(); }, 600);
    }
  }
  setInterval(poll, 500);
  setInterval(() => {
    document.getElementById("clock").textContent = new Date().toTimeString().slice(0, 8);
  }, 250);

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


def stamps(area):
    """Describes every session's files: the globe's whole page, and each region's own folder."""
    globe = os.path.join(area, SHELL)
    sessions = {SHELL: {**stamp(globe), "started": os.path.isdir(globe)}}
    for name in REGIONS:
        session = os.path.join(area, name)
        sessions[name] = {**stamp(os.path.join(session, "regions", name)), "started": os.path.isdir(session)}
    page = os.path.exists(os.path.join(globe, "index.html"))
    # The page compares times with this clock, which may not agree with the browser's.
    return {"sessions": sessions, "page": page, "now": time.time()}


class Handler(http.server.SimpleHTTPRequestHandler):
    area = ""
    stage = ""

    def do_GET(self):
        url = urllib.parse.urlsplit(self.path)
        if url.path == "/__film":
            page = FILM_PAGE.replace("__SHELL__", json.dumps(SHELL))
            page = page.replace("__REGIONS__", json.dumps(REGIONS)).replace("__CELLS__", json.dumps(cells()))
            return self.reply("text/html; charset=utf-8", page.encode())
        if url.path == "/__stamp":
            return self.reply("application/json", json.dumps(stamps(self.area)).encode())
        if url.path == "/__stage":
            at = urllib.parse.parse_qs(url.query).get("at", [""])[0]
            if at != Handler.stage:
                Handler.stage = at
                print(f'the page is at "stage": [{at.replace(",", ", ")}] of the screen (for the plan)', flush=True)
            return self.reply("text/plain", b"")
        return super().do_GET()

    def translate_path(self, path):
        # A region's files come from the session of the same name, once it has started.
        parts = urllib.parse.urlsplit(path).path.split("/")
        owner = SHELL
        if len(parts) > 3 and parts[1] == "regions" and parts[2] in REGIONS:
            if os.path.isdir(os.path.join(self.area, parts[2])):
                owner = parts[2]
        self.directory = os.path.join(self.area, owner)
        return super().translate_path(path)

    def reply(self, content_type, body):
        self.send_response(200)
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
    Handler.area = os.path.abspath(os.path.expanduser(sys.argv[1]))
    port = int(sys.argv[2]) if len(sys.argv) > 2 else 8765
    with http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler) as server:
        print(f"serving {Handler.area} at http://127.0.0.1:{port}/__film", flush=True)
        server.serve_forever()


if __name__ == "__main__":
    main()
