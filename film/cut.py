#!/usr/bin/env python3
"""Cuts the Covalent film from its recordings, as a plan file lays it out.

Usage: cut.py PLAN [--out FILM] [--crf N]

PLAN is JSON; plan.example.json is the film's storyboard with made-up times.

  sources  names for the recordings, as paths relative to the plan
  stage    where the wall page sat on the recorded screen, as planet_server.py printed it
  shots    the film in order; each is a slide or a stretch of one recording

A slide is {"slide": text}, with "small" for a second line and "logo" for Covalent's mark.
A stretch is {"from": source, "start": S, "end": S}, in seconds of that recording. "len" is
how long it lasts in the film, which speeds it up or slows it down. "caption" is drawn over
it, and {speed} in a caption becomes the speed-up. What a stretch shows is one of:

  "view": "stage"       the whole wall page
  "view": "planet"      the planet's tile of the wall
  "view": 3             one plot's tile of the wall, by its number
  "crop": [x, y, w, h]  a part of the frame, as fractions of it
  neither               the whole frame; an upright recording is a phone's, and is shown
                        in a phone's outline with "say" as words beside it

Slides and captions are drawn by headless Chrome, because not every ffmpeg can draw text.
The film has no sound.
"""
import argparse
import html
import json
import os
import subprocess
import sys
import tempfile

from planet_server import cells

CHROME = os.environ.get("CHROME", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
WIDTH, HEIGHT, FPS = 1280, 720, 30
GROUND, TEXT, MUTED, ACCENT = "#18181b", "#e9e1fb", "#8b8794", "#8f6cf5"
SANS = "-apple-system,Helvetica,sans-serif"
# The phone stands this tall in the frame, this far from its top.
PHONE_HEIGHT, PHONE_TOP = 640, 40

SLIDE = f"""<body style="margin:0;height:100vh;background:{GROUND};color:{TEXT};display:grid;
place-items:center;text-align:center;font-family:{SANS}"><div style="max-width:1040px">
{{logo}}<div style="font-size:64px;font-weight:700;line-height:1.15">{{text}}</div>
<div style="font-size:28px;margin-top:26px;color:{MUTED}">{{small}}</div></div></body>"""

CAPTION = f"""<body style="margin:0;background:transparent">
<div style="position:absolute;left:36px;bottom:36px;padding:13px 22px;border-radius:12px;
background:rgba(24,24,27,.82);color:{TEXT};font:600 32px {SANS}">{{text}}</div></body>"""

# The outline is a hole in the ground colour, which the phone's recording shows through.
PHONE = f"""<body style="margin:0;background:transparent">
<div style="position:absolute;left:{{left}}px;top:{PHONE_TOP}px;width:{{width}}px;height:{PHONE_HEIGHT}px;
border-radius:40px;box-shadow:0 0 0 5px #3f3f46,0 0 0 2000px {GROUND}"></div>
<div style="position:absolute;left:{{words}}px;right:90px;top:0;bottom:0;display:flex;
align-items:center;color:{TEXT};font:600 50px/1.25 {SANS}">{{say}}</div></body>"""


def render(folder, name, page, transparent):
    """Draws one page to a PNG the size of the film."""
    source = os.path.join(folder, name + ".html")
    image = os.path.join(folder, name + ".png")
    with open(source, "w", encoding="utf-8") as file:
        file.write("<!doctype html><meta charset='utf-8'>" + page)
    command = [CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars"]
    if transparent:
        command.append("--default-background-color=00000000")
    command += [f"--window-size={WIDTH},{HEIGHT}", f"--screenshot={image}", "file://" + source]
    subprocess.run(command, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return image


def frame_size(recording):
    """Reads a recording's width and height."""
    probe = subprocess.run(
        ["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height",
         "-of", "csv=p=0", recording],
        check=True, capture_output=True, text=True,
    ).stdout.split(",")
    return int(probe[0]), int(probe[1])


def logo():
    """Returns Covalent's mark in the colours it wears on a dark page."""
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "docs", "logo.svg")
    with open(path, encoding="utf-8") as file:
        mark = file.read().replace("@media (prefers-color-scheme: dark)", "@media all")
    return f'<div style="width:190px;margin:0 auto 18px">{mark}</div>'


def slide(shot, folder, name):
    """Lays out a slide: its inputs, its filters, and how long it lasts."""
    page = SLIDE.format(
        logo=logo() if shot.get("logo") else "",
        text=html.escape(shot["slide"]), small=html.escape(shot.get("small", "")))
    image = render(folder, name, page, False)
    return ["-loop", "1", "-framerate", str(FPS), "-i", image], "[0:v]null[shot]", shot.get("len", 2.5)


def tile(plan, view):
    """Finds the part of the recorded screen that a view of the wall page covers."""
    left, top, width, height = plan["stage"]
    if view == "stage":
        return left, top, width, height
    if str(view) not in cells():
        sys.exit(f'no tile is named "{view}"; the wall has {", ".join(cells())}')
    index = cells().index(str(view))
    return left + index % 3 * width / 3, top + index // 3 * height / 3, width / 3, height / 3


def stretch(plan, shot, folder, name):
    """Lays out a stretch of a recording: its inputs, its filters, and how long it lasts."""
    if shot["from"] not in plan["sources"]:
        sys.exit(f'{name} is from "{shot["from"]}", which the plan\'s sources do not name')
    recording = os.path.join(plan["folder"], plan["sources"][shot["from"]])
    took = shot["end"] - shot["start"]
    length = shot.get("len", took)
    speed = took / length
    inputs = ["-ss", str(shot["start"]), "-t", str(took), "-i", recording]
    paced = f"[0:v]setpts=(PTS-STARTPTS)/{speed:.4f},fps={FPS}"
    drawn = []
    width, height = frame_size(recording)
    if height > width and "crop" not in shot and "view" not in shot:
        phone = round(PHONE_HEIGHT * width / height / 2) * 2
        left = 190 if shot.get("say") else (WIDTH - phone) // 2
        graph = (
            f"color=c={GROUND.replace('#', '0x')}:s={WIDTH}x{HEIGHT}:r={FPS}[ground];"
            f"{paced},scale={phone}:{PHONE_HEIGHT},setsar=1[phone];"
            f"[ground][phone]overlay={left}:{PHONE_TOP}:shortest=1[v0]"
        )
        page = PHONE.format(left=left, width=phone, words=left + phone + 90, say=html.escape(shot.get("say", "")))
        drawn.append(render(folder, name + "-phone", page, True))
    else:
        x, y, w, h = shot.get("crop") or (tile(plan, shot["view"]) if "view" in shot else (0, 0, 1, 1))
        graph = (
            f"{paced},crop=iw*{w:.5f}:ih*{h:.5f}:iw*{x:.5f}:ih*{y:.5f},"
            f"scale={WIDTH}:{HEIGHT}:force_original_aspect_ratio=increase,crop={WIDTH}:{HEIGHT},setsar=1[v0]"
        )
    if "caption" in shot:
        text = html.escape(shot["caption"].format(speed=round(speed)))
        drawn.append(render(folder, name + "-caption", CAPTION.format(text=text), True))
    for number, image in enumerate(drawn):
        inputs += ["-loop", "1", "-framerate", str(FPS), "-i", image]
        graph += f";[v{number}][{number + 1}:v]overlay=shortest=1[v{number + 1}]"
    return inputs, f"{graph};[v{len(drawn)}]null[shot]", length


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("plan")
    parser.add_argument("--out", default="film.mp4")
    parser.add_argument("--crf", type=int, default=24, help="quality; raise it to shrink the file")
    args = parser.parse_args()
    with open(args.plan, encoding="utf-8") as file:
        plan = json.load(file)
    plan["folder"] = os.path.dirname(os.path.abspath(args.plan))

    with tempfile.TemporaryDirectory() as folder:
        # Each shot is encoded alone, seeking into its recording, and the shots are joined
        # without encoding again. One graph over a long recording would hold every later
        # shot in memory while the earlier ones were written.
        listing = os.path.join(folder, "shots.txt")
        total = 0.0
        with open(listing, "w", encoding="utf-8") as shots:
            for number, shot in enumerate(plan["shots"]):
                name = f"shot{number:02d}"
                if "slide" in shot:
                    inputs, graph, length = slide(shot, folder, name)
                else:
                    inputs, graph, length = stretch(plan, shot, folder, name)
                piece = os.path.join(folder, name + ".mp4")
                subprocess.run(
                    ["ffmpeg", "-y", "-hide_banner", "-loglevel", "error", *inputs,
                     "-filter_complex", f"{graph};[shot]format=yuv420p[out]", "-map", "[out]",
                     "-t", f"{length:.3f}", "-r", str(FPS), "-c:v", "libx264", "-crf", str(args.crf),
                     "-preset", "slow", "-video_track_timescale", "15360", "-an", piece],
                    check=True,
                )
                shots.write(f"file '{piece}'\n")
                total += length
        subprocess.run(
            ["ffmpeg", "-y", "-hide_banner", "-loglevel", "error", "-f", "concat", "-safe", "0",
             "-i", listing, "-c", "copy", "-movflags", "+faststart", args.out],
            check=True,
        )
    size = os.path.getsize(args.out) / 1e6
    print(f"{args.out}: {total:.1f} seconds, {size:.1f} MB")
    if size > 10:
        print("over 10 MB, GitHub's limit for a README video; try a higher --crf or shorter shots")


if __name__ == "__main__":
    main()
