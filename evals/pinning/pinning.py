#!/usr/bin/env python3
"""Scores what chats pin to memory, with a real model.

    python3 evals/pinning/pinning.py run CASES [--model M] [--repeat N]
    python3 evals/pinning/pinning.py export DATABASE FILE

`run` sends each case's messages to a new chat of the debug build, whose memory starts empty and
whose data is thrown away. A case's `pin` lists the facts that should be saved, each as words that
one saved fact must contain; `gone` lists words that no saved fact may contain. A saved fact that
matches nothing is a wrong pin.

`export` writes recent chats of a Covalent database as cases for you to mark, by filling in `pin`.
Your chats are private: keep the file out of any repository.
"""
import argparse, json, os, pathlib, socket, sqlite3, subprocess, sys, tempfile, time, urllib.request
from concurrent.futures import ThreadPoolExecutor

ROOT = pathlib.Path(__file__).resolve().parents[2]


class App:
    """App is one Covalent on a folder of its own, signed in to the model as you are."""

    def __init__(self, model):
        self.home = tempfile.TemporaryDirectory(dir="/tmp")
        data = pathlib.Path(self.home.name) / "data"
        env = {
            **os.environ,
            "COVALENT_DATA_DIR": str(data),
            "COVALENT_WEB_DIR": self.home.name,
            "XDG_CACHE_HOME": f"{self.home.name}/cache",
        }
        for name in ["COVALENT_MCP_SERVERS", "COVALENT_GOOGLE_CLIENT_ID", "COVALENT_GOOGLE_CLIENT_SECRET"]:
            env.pop(name, None)
        if model:
            env["COVALENT_MODEL"] = model
        # Another process may take the port between finding it and using it.
        for _ in range(5):
            port = free_port()
            env["COVALENT_PORT"] = str(port)
            self.process = subprocess.Popen(
                [ROOT / "target/debug/covalent"], env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True
            )
            if "serving" in self.process.stdout.readline():
                break
        else:
            sys.exit("covalent did not start")
        self.url = f"http://127.0.0.1:{port}"
        self.token = (data / "token").read_text().strip()

    def call(self, method, path, body=None):
        request = urllib.request.Request(self.url + path, method=method)
        request.add_header("Authorization", f"Bearer {self.token}")
        if body is not None:
            request.add_header("Content-Type", "application/json")
            request.data = json.dumps(body).encode()
        with urllib.request.urlopen(request, timeout=60) as response:
            return json.load(response)

    def say(self, chat, number, text):
        self.call("POST", f"/api/chats/{chat}/messages", {"request_id": f"r{number}", "text": text})
        end = time.time() + 180
        while time.time() < end:
            messages = self.call("GET", f"/api/chats/{chat}")["messages"]
            if all(m["status"] != "pending" for m in messages):
                if messages[-1]["status"] != "complete":
                    raise RuntimeError(f"reply {messages[-1]['status']}: {messages[-1]['reason']}")
                return
            time.sleep(0.3)
        raise RuntimeError("no reply in three minutes")

    def close(self):
        self.process.terminate()
        self.process.wait()
        self.home.cleanup()


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def judge(case, facts):
    """Judge returns the wanted facts that are missing and the saved ones nobody wanted."""
    has = lambda fact, words: all(word.lower() in fact.lower() for word in words)
    missing = [words for words in case["pin"] if not any(has(fact, words) for fact in facts)]
    wrong = [
        fact
        for fact in facts
        if not any(has(fact, words) for words in case["pin"]) or any(has(fact, [w]) for w in case.get("gone", []))
    ]
    return missing, wrong


def attempt(case, model):
    app = App(model)
    try:
        chat = app.call("POST", "/api/chats", {})["chat"]["id"]
        for number, text in enumerate(case["messages"]):
            app.say(chat, number, text)
        return [fact["text"] for fact in app.call("GET", "/api/memory")["facts"]]
    finally:
        app.close()


def run(args):
    cases = [json.loads(line) for line in open(args.cases) if line.strip()]
    unmarked = [case["id"] for case in cases if case["pin"] is None]
    cases = [case for case in cases if case["pin"] is not None] * args.repeat
    wanted = found = saved = wrong_pins = failed = 0
    with ThreadPoolExecutor(4) as pool:
        attempts = [(case, pool.submit(attempt, case, args.model)) for case in cases]
        for case, result in attempts:
            try:
                facts = result.result()
            except Exception as error:
                failed += 1
                print(f"ERROR {case['id']}: {error}")
                continue
            missing, wrong = judge(case, facts)
            wanted += len(case["pin"])
            found += len(case["pin"]) - len(missing)
            saved += len(facts)
            wrong_pins += len(wrong)
            print(f"{'ok   ' if not missing and not wrong else 'WRONG'} {case['id']}: {facts}")
            for words in missing:
                print(f"      not saved: {words}")
            for fact in wrong:
                print(f"      should not be saved: {fact}")
    print(f"\nsaved {found} of {wanted} facts worth saving; {wrong_pins} of {saved} saved facts were wrong")
    if failed or unmarked:
        print(f"not scored: {failed} failed, {len(unmarked)} unmarked")


def export(args):
    db = sqlite3.connect(f"file:{args.database}?mode=ro", uri=True)
    cases = []
    for chat, title in db.execute("SELECT id, title FROM chats ORDER BY updated_at_ms DESC"):
        rows = db.execute("SELECT role, text, activity, attachments FROM messages WHERE chat_id = ? ORDER BY rowid", [chat]).fetchall()
        # Replaying a chat repeats what it did, so only chats that just talked are fit for it.
        tools = {action["tool"] for row in rows for action in json.loads(row[2] or "[]")}
        texts = [text for role, text, _, attachments in rows if role == "user" and text]
        if tools or any(json.loads(row[3] or "[]") for row in rows) or not 1 <= len(texts) <= 12:
            continue
        cases.append({"id": chat, "title": title, "messages": texts, "pin": None})
        if len(cases) == args.count:
            break
    descriptor = os.open(args.file, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with open(descriptor, "w") as out:
        out.writelines(json.dumps(case, ensure_ascii=False) + "\n" for case in cases)
    print(f"wrote {len(cases)} chats to {args.file}; set each `pin` to [] or to the facts worth saving")


parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
commands = parser.add_subparsers(required=True)
command = commands.add_parser("run")
command.add_argument("cases")
command.add_argument("--model")
command.add_argument("--repeat", type=int, default=1)
command.set_defaults(do=run)
command = commands.add_parser("export")
command.add_argument("database")
command.add_argument("file")
command.add_argument("--count", type=int, default=40)
command.set_defaults(do=export)
args = parser.parse_args()
args.do(args)
