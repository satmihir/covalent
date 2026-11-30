#!/bin/bash
# Sets the stage on this Mac for one take of the Covalent film.
#
#   film/shoot.sh
#
# planet_server.py must already answer on FILM_PORT (default 8765). Start it on the machine
# Covalent runs on, on port 8765 there. If that is another machine, forward its port to
# FILM_PORT here first:
#   ssh -N -L 8765:127.0.0.1:8765 HOST
# This opens the wall page in a window of its own below the menu bar, copies the globe's
# brief to the clipboard, and prints the take's steps. FILM_TOP is the menu bar's height in
# points (default 38).
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
port=${FILM_PORT:-8765}
top=${FILM_TOP:-38}

if ! curl -fs "http://127.0.0.1:$port/__stamp" >/dev/null; then
  echo "nothing answers on port $port; start planet_server.py, and forward its port if it is remote" >&2
  exit 1
fi

# The page is as wide as the screen and as close to 16:9 as the screen has room for.
read -r width screen <<<"$(osascript -e 'tell application "Finder" to get bounds of window of desktop' | awk -F', ' '{print $3, $4}')"
height=$((width * 9 / 16 + 28))
if [ "$height" -gt $((screen - top)) ]; then height=$((screen - top)); fi

profile=$(mktemp -d)
trap 'rm -rf "$profile"' EXIT
open -na "Google Chrome" --args --app="http://127.0.0.1:$port/__film" \
  --user-data-dir="$profile" --no-first-run --no-default-browser-check \
  --window-position="0,$top" --window-size="$width,$height"
pbcopy < "$here/globe-brief.txt"

cat <<NOTE

Stage is set. The globe's brief is on the clipboard, and lines.txt has what to type and say.

  1. Turn on Do Not Disturb on the Mac and the phone. Start a full-screen recording of this
     screen (Cmd-Shift-5).
  2. Open Covalent in your own browser, over the wall page. Type the desk line, paste the
     brief, and agree to the read-back. The address bar shows your tailnet name, so the
     plan should crop below it.
  3. When Covalent says the globe has started, put its window away. The page beneath shows
     the globe being built.
  4. When the globe's notice arrives, start a screen recording on the phone, open Covalent
     there, and give it one idea at a time, each with its own model. The page turns into
     the wall when the first session takes a plot.
  5. When every session has finished, come back. Click a tile's name to fill the window
     with it, and h hides the names. Take the shots the film ends on: the best plots up
     close (their numbers fly there), the planet turning through a night (0), then stop
     both recordings.

Then copy plan.example.json, give it the real times and the "stage" line that
planet_server.py printed, and run:   python3 $here/cut.py plan.json

Press Enter here when the take is over; it removes the window's temporary profile.
NOTE
read -r _
