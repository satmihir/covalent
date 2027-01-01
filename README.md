<p align="center"><img src="docs/logo.svg" width="150" alt=""></p>

# Covalent

**Talk to your own AI agents.** Covalent is a voice and chat app you host
yourself: speak to it from your phone, and have it start and steer coding work
on your own computer.

It runs on a machine you own. You reach it from a browser or the iPhone app,
type or talk, and it answers with the model you picked. Ask it to fix
something in one of your repositories and it hands the work to a coding agent
on its own git branch, then tells you when the agent is done. Ask how it's
going, give it more to do, or stop it, without touching a keyboard.

## What you can do with it

- **Talk hands-free.** Voice mode listens, sends what you said when you pause,
  and reads the reply aloud as it is written. Talk over it to interrupt. In
  the iPhone app it keeps going with the phone locked.
- **Steer coding agents by voice.** "Start a session in my-app to fix the flaky
  login test and open a pull request." The agent works in its own git worktree,
  keeps going after the reply, and survives a restart of Covalent. Follow jobs
  on their cards or the Work page, answer a choice, and steer or stop them.
  "What are my sessions doing?" tells you what git shows, not only what the
  agent says it did. The agent is [re:agent](https://github.com/satmihir/re-agent),
  which is built in, or Claude Code if you have it installed.
- **Pick the model for each chat.** OpenAI and Claude models, each with its
  reasoning effort, from one grid, on a ChatGPT plan or your own API keys.
  Switch in the middle of a chat and the history comes along.
- **Work with files and pictures.** Chats have folders for files; forks share their folder. Drop
  files in, and the model reads and edits them, looks at pictures, and, with
  an OpenAI key, makes new ones.
- **Search the web**, with the pages it used listed under the reply.
- **Keep it yours.** One program, one data folder, on your machine. Your chats
  and files stay there. Covalent sends what the model or voice needs to the
  provider you chose. If you opt in to [MCP tools](#lan-mcp-tools), tool
  metadata and results, including image previews, can also reach the model provider.
  If you turn on notifications, encrypted messages go through your browser's
  push service. Those for the iPhone app go through Apple, which can read them.

## Is it for you?

Covalent is for one person, on their own Mac or Linux machine, who is at home
in a terminal. It is not a hosted service and has no accounts: one access
token is the whole login.

A few things are rougher than they will be. For now:

- You build it from source. There is no download to install yet.
- The iPhone app is installed from Xcode, and with a free Apple ID it has to be
  installed again every 7 days.
- Voice needs an OpenAI API key, whichever model the chat itself uses.

## Quick start

You need [Rust](https://rustup.rs) (the right version installs itself), Node
20 or newer, and a way to reach a model: a ChatGPT plan, or an OpenAI or
Anthropic API key.

```bash
git clone https://github.com/satmihir/covalent && cd covalent
(cd web && npm install && npm run build)
cargo build --release
```

Sign in to a ChatGPT plan, or skip this and set `OPENAI_API_KEY` or
`ANTHROPIC_API_KEY` instead:

```bash
./target/release/covalent reagent login
```

Start it, and print the access token it made for you:

```bash
./target/release/covalent
```

```bash
./target/release/covalent token
```

Open <http://127.0.0.1:7420> and paste the token. That is a working chat. From
there:

- [Voice](#voice): start Covalent with `OPENAI_API_KEY` set.
- [Your phone](#using-it-from-a-phone): reach it over Tailscale, in Safari or
  the [iPhone app](#the-iphone-app-in-progress).
- [Coding sessions](#coding-sessions): they need `git` and the GitHub CLI,
  `gh`, signed in.
- [Claude Code](#claude-code): used for coding sessions if you have it
  installed and signed in.

## Before you reach it from anywhere else

Covalent listens only on its own machine. Getting to it from your phone means
putting something in front of it, and then these matter:

- **The access token is the only lock.** Whoever has it can read every chat
  and its files, and can start coding sessions.
- **Coding sessions are not sandboxed.** A session runs commands as you, with
  your git and `gh` credentials. The chat starts one as soon as you ask,
  with no confirmation. The session keeps to its own branch because it is
  told to, not because anything stops it.
- **Spending is not capped.** Work starts as soon as you ask for it. The card in
  the chat shows it, with a Stop button.
- **Keep it to your own devices.** [Tailscale Serve](#using-it-from-a-phone)
  does that. Never put it on the public internet.
- **Voice goes to OpenAI:** what you say, and the text of each reply read
  aloud, also in chats whose model is Claude.

## How it's built

The backend is one Rust binary that embeds re:agent as a library through its
Session API; the frontend is a small React app it serves. Each chat is a
re:agent Session. Covalent keeps the displayed transcript and titles in its
own SQLite file. Coding sessions, of re:agent and Claude Code alike, run through
[reactor](https://github.com/satmihir/reactor), a library that starts, resumes,
stops and follows coding agents as processes of their own; what those agents can
do is added there, not here. New chats can ask questions through fixed, voice-accessible
[declarative widgets](docs/reagent-widget-tool.md); the tool is exclusive to
Covalent's embedded re:agent runtime, not Claude Code or detached coding CLIs.

Copyright 2026 Mihir Sathe. Covalent is licensed under the
[Apache License 2.0](LICENSE).

The rest of this page is the reference.

## Running it

You need Rust (the toolchain is pinned in `rust-toolchain.toml`), Node 20 or
newer, and re:agent credentials: `reagent login` for a ChatGPT plan, or
`OPENAI_API_KEY` / `ANTHROPIC_API_KEY` in the environment.

```bash
cd web && npm install && npm run build && cd ..
cargo run --release
```

Then open <http://127.0.0.1:7420> and [sign in](#signing-in).

For frontend work, keep the binary running and start Vite, which proxies `/api`
to it and reloads on save:

```bash
cd web && npm run dev
```

## Settings

| Variable | Default | Meaning |
|---|---|---|
| `COVALENT_PORT` | `7420` | Loopback port to listen on. |
| `COVALENT_DATA_DIR` | `~/.covalent` | Where the chat store lives. |
| `COVALENT_WEB_DIR` | `web/dist` | The built frontend. |
| `COVALENT_MODEL`, `COVALENT_EFFORT` | `gpt-6-sol` with OpenAI credentials, else re:agent's default; the model's own effort | Model and reasoning effort for new chats whose model was not picked. |
| `COVALENT_TITLE_MODEL`, `COVALENT_TITLE_EFFORT` | re:agent's defaults | Model and effort for writing titles. |
| `COVALENT_NOTES_MODEL`, `COVALENT_NOTES_EFFORT` | unset; the model's own effort | Model and effort for taking [notes](#notes) of chats. Without a model none are taken. |
| `REAGENT_MODEL` | re:agent's provider default | CLI model for new re:agent coding sessions unless overridden. Also applies wherever chats or titles defer to re:agent. |
| `COVALENT_CLAUDE_CODE` | `claude` on the `PATH` | The Claude Code program that [Claude Code sessions](#claude-code) run. |
| `COVALENT_HOSTS` | none | Extra host names to answer to, separated by commas, such as a Tailscale name. |
| `COVALENT_MCP_SERVERS` | unset | Comma-separated re:agent MCP server aliases for discovery in regular chat threads. |
| `COVALENT_GOOGLE_CLIENT_ID`, `COVALENT_GOOGLE_CLIENT_SECRET` | unset | The Google client that [Google account](#google-account) sign-in uses. Set both or neither. |
| `COVALENT_APNS_KEY`, `COVALENT_APNS_TEAM` | unset | The Apple push key file and team ID that [iPhone notifications](#notifications-on-the-iphone) need. |
| `COVALENT_APNS_HOST` | Apple's own addresses | An address that takes iPhone notifications in Apple's place, such as `http://127.0.0.1:8080`, to try them without Apple. Covalent names it when it starts. |
| `COVALENT_CHECKS_WAIT` | `120` | Seconds to wait for a pull request's first check before counting it as one [without checks](#coding-sessions). |

An empty `COVALENT_DATA_DIR` uses the default, just like an unset one. Earlier
versions treated an empty value as the working directory; if you kept chats
there, set `COVALENT_DATA_DIR` to that directory explicitly to find them. A
relative data directory is resolved against the working directory where Covalent
starts; use the same location when starting it from another directory.

For a catalog model, an unsupported `COVALENT_EFFORT`,
`COVALENT_TITLE_EFFORT` or `COVALENT_NOTES_EFFORT` stops startup with an error
naming the setting and model. Unlisted models may use gateway-specific efforts
and are not checked against the catalog.

re:agent's own settings, such as `REAGENT_OPENAI_BASE_URL`, apply as usual.
Sessions are saved in re:agent's session store with the origin label
`covalent`, which keeps them out of the CLI's session picker and `--continue`.

### LAN MCP tools

MCP is off by default. To enable it, configure named servers in
`reagent/mcp.json` under the Covalent service account's configuration directory
(`~/Library/Application Support` on macOS or `$XDG_CONFIG_HOME`, defaulting to
`~/.config`, on Linux). Then restart Covalent with, for example,
`COVALENT_MCP_SERVERS=home,notes`. This applies to new and reopened regular
chat threads, not titles or coding sessions. Unset the setting and restart to
remove access; this does not erase earlier conversation history.

Open **MCP** next to **Files** to turn individual servers off or back on for
one chat, including before the first message. The count shows enabled servers
out of those configured. New chats start with all configured servers enabled.
Changes are saved with the chat across devices and apply to future calls, not
results already in context. Wait until the reply finishes to change access.

LAN servers must offer Streamable HTTP over verified HTTPS. Keep CA files and
bearer credentials on the Covalent host. Run `covalent reagent mcp inspect home`
under the same account and environment to check connectivity and list tools
without invoking them. See the [LAN MCP plan](docs/covalent-mcp-plan.md) for a
configuration example. Discovery can share untrusted tool metadata with the
model provider.

Tell the model what each server is for. Add a one-line `"description"`, for
example `"description": "Cameras and the garage door at home"`, to a server in
`mcp.json`. It is shown to the model next to the server's name in every chat
that has the server on, including chats that already exist, the next time they
open. It is at most 200 bytes and it is your own instruction to the model, so
do not paste text from the server into it. Without one, the model has only the
server's name to go on. Restart Covalent after editing `mcp.json`.

Once a chat has looked up a tool, it can call that tool again in later turns
without looking it up first, unless the server has changed the tool's
description or inputs.

Only register tools you trust to run without asking. For example, adding
`"read_only_tools": ["list_cameras", "get_snapshot"]` to a server in `mcp.json`
allows repeated reads, including new captures, without review. Names are exact,
case-sensitive and specific to that server. Server hints do not grant access.

For other calls the chat shows the exact server, tool and arguments.
Choose **Deny** or **Allow once**; an identical repeat needs fresh approval.
Any signed-in device can decide. Typing or speaking an answer does not approve
a call. Voice mode stops for review without cancelling the reply; start it again
when you're ready. Unanswered requests expire after two minutes.

Tool arguments go to the selected MCP server. Results can reach the model
provider. Validated tool image previews appear inline in the chat, grouped by
call, and remain in that chat's history. An image-capable model can also see
these previews, including in later turns that retain the result. This does not
require image generation. The current MCP runtime admits only the first image
in each result; separate calls can each show an image. Covalent does not fetch
image links returned by tools. See [tool image delivery](docs/tool-images.md).

If a reply warns that the server may have acted,
check the remote state before asking Covalent to try again. Covalent does not
retry an uncertain call.

### Google account

Chats can read your Gmail, Calendar, Drive, Docs, Sheets, Slides and Tasks
through the MCP servers Google runs. Access is read only: the sign-in asks for
read scopes alone, so Google refuses anything that would change your data.

Google needs to know which app is asking, so set up a client of your own once:

1. In [Google Cloud](https://console.cloud.google.com/), make a project and
   turn on the MCP API of each product you want.
2. Set up its consent screen. Reports say sign-ins of an "External" app in
   "Testing" end after seven days; publishing the app avoids that. Google then
   warns that the app is unverified, which for your own client is expected.
3. Create an OAuth client of type **Web application**. Its redirect address is
   shown under **Connections** in Covalent's sidebar. It depends on the name you
   open Covalent by, so register one for each name you will sign in from.
4. Set `COVALENT_GOOGLE_CLIENT_ID` and `COVALENT_GOOGLE_CLIENT_SECRET` where
   Covalent starts, and restart it.

Then open **Connections**, pick what chats can read, and choose **Connect
Google**. In the iPhone app this opens Safari; go back to the app when it says
Google is connected.

Each product is a server in the chat's **MCP** panel, where you can turn it off
for one chat. Gmail is the other way round: it is off in every chat, old and
new, until you turn it on there. Anyone can send you mail, and chats can search
the web, so a message could try to talk a chat into putting private text in a
search. Turn Gmail on in chats where you want it, and off when you are done.

Reads run without asking. What they return goes to the model you are talking to
and stays in the chat's history. Long documents and threads are cut at 32 KiB.

Covalent keeps the sign-in in `google.json` in its data folder, readable only by
its own account, and never sends it to the browser or the model. Coding sessions
run as that account too, so they could read the file. **Disconnect** deletes it
and asks Google to revoke it.

## Signing in

Covalent makes a random access token the first time it starts and keeps it in
its data folder as `token`, readable only by you. Print it with:

```bash
./target/release/covalent token
```

A browser asks for it once and then remembers for a year, in a cookie the page's
scripts cannot read. If you opened a chat or live-session link, sign-in returns
you to that view. Any other client sends it with each request as
`Authorization: Bearer <token>`. Every request needs it, including ones from
this machine: behind a proxy, every request looks like one of those. The one
exception is the page Google sends you back to after a
[Google sign-in](#google-account), which needs the one-time code Covalent gave
that sign-in instead.

The token is the whole of Covalent's access control. There are no accounts, and
anyone who has it can read and use every chat, its files, and the coding
sessions. To sign every device out, delete the `token` file and restart; the
next start makes a new one. You may also write a token of your own into the
file, at least 32 letters, digits, `-` or `_`.

## Personalization

Personalization, at the bottom of the sidebar, holds four fields for every
chat: extra instructions and context, a nickname, an occupation, and more about
you. They are saved in Covalent's store. A Session's instructions are fixed
when it opens, so the fields reach a chat's model ahead of your next message
there (the thread shows only what you typed), framed as your own context rather
than as Covalent's rules. A chat is told once per change, new or already open:
the text stays in its history, so later turns neither repeat it nor disturb the
provider's cached prompt. Clearing every field tells each chat, once, to
disregard the earlier personalization. Empty fields add nothing, title requests
never see them, and the free text fields are capped at 4000 bytes each. When a
very long chat is summarized, by re:agent on its own or to recover from an
interrupted reply, Covalent sends the current personalization again with your
next message.

## Memory

A chat can pin a fact about you with its `remember` tool, and every other chat
then knows it. The bar is high, because the facts go into every chat: they take
at most 4096 bytes together, and a full memory takes a new one only in place of
an old one. A chat saves without asking. Its reply shows what it saved, with
Undo, which also brings back a fact the new one replaced.

Memory, at the bottom of the sidebar, lists the facts and lets you edit and
delete them. They reach a chat the way personalization does, once per change,
so a chat that read a fact is told when it is gone. Chats opened before this
feature are told the facts but cannot save any, as a chat's tools are fixed when
it opens.

A chat can also search what was said in all other chats with its `search_memory`
tool. Chats from before this feature can be found, but cannot search.

The search goes by words. To also find what was said in other words, put
`config.json`, `tokenizer.json` and `model.safetensors` (133 MB) of
[bge-small-en-v1.5](https://huggingface.co/BAAI/bge-small-en-v1.5) into
`memory/model/` in Covalent's data folder and start Covalent again. The model
runs in Covalent itself, so nothing leaves the computer, and it reads English
only. It works through the messages you have in the background, on one processor
core, which takes minutes for a few thousand. Chats opened from then on are told
how to search with it. On x86-64 it needs a processor with AVX2 and FMA. Memory's
own search, below, always goes by words.

There are two ways to forget, and neither can be undone:

- **Forget what was said.** Memory searches past messages too, and forgets the
  ones you pick: no chat finds them again. They stay readable in their own chat.
  Deleting a pinned fact searches for the messages it may have come from.
- **Delete a chat,** from its menu in the sidebar. This erases its messages,
  unshared files, re:agent Session and traces. Facts it pinned stay until you delete
  them in Memory. What another chat found in it stays in that
  chat, as do previews of its pictures in re:agent's shared cache, and copies in
  your backups. A chat that is replying has to finish first.

After each reply, the title model also reads your message for lasting facts and
collects evidence for them, such as the days you mentioned them on. This is one
more small request per message, and nothing is pinned by it yet. The command
`covalent candidates` prints the facts and what would be pinned.

### Notes

Set `COVALENT_NOTES_MODEL`, and that model reads each chat once nothing was said
in it for 30 minutes, starting with all the chats you have, the oldest first.
This sends their text to the model's provider, which may be another than the one
you had the chat with. It writes short notes about you, by topic, and corrects
earlier ones.

A new chat is told the topics. With `search_memory` it can get the notes on
one, which answers a broad question, such as what your hobbies are, better than
searching messages does. An ordinary search returns up to 8 notes ahead of the
messages. Chats opened earlier get those too, but are not told the topics.

Memory lists the notes under the pinned facts, each with the messages it came
from. Take out a note that is wrong with Wrong, which keeps its messages, or have
the messages forgotten, which takes their notes along. Forgetting messages
elsewhere and deleting a chat do that too. A chat keeps the notes it looked up
and the topics it was told.

If the model cannot be reached, Covalent tries again after an hour. A chat that
it answers three times with something else than notes is passed over, and the log
says so.

All of memory is in `memory/` in Covalent's data folder, kept by
[Distill](https://github.com/satmihir/distill).

## Incognito

The hat-and-glasses button at the top of the sidebar starts an incognito chat.
Type or talk as usual, voice mode included; the chat is marked Incognito
throughout, and voice mode plays two short tones when it starts in one. It
ends with End incognito, by saying "end incognito" in voice mode, by leaving
it for another chat, after 30 minutes with nothing happening, or when Covalent
stops. Then it is gone.

While it lasts, it is kept only in Covalent's memory, never in the store or
anywhere on disk: no messages, title, files, search index, memory or log
lines with what was said. re:agent keeps the model's side in memory too, with
no saved Session or trace. It reads no personalization or memory and saves
none, and it has no tools but web search: no files, pictures, connected
servers, Google or coding sessions. It is never in the sidebar, and its
address is `/incognito`, without the chat's ID. A reload of the page leaves
the chat behind, to end by itself.

Its words still go to the chat model's provider and, in voice, to OpenAI, as
in any chat, and what they keep is up to them. Covalent asks OpenAI's chat API
not to store responses; its speech requests have no such setting. Nor can
Covalent keep the computer from writing its memory to swap.

## Web search

New chats can search the web through the provider's hosted search (re:agent's
`web_search` option). While a search runs the reply shows "Searching the web…";
a finished reply lists the pages it cites under the text. Title requests never
search. Chats created before search was added keep their saved setting.

## Conversation confirmations

New chats can ask a Yes/No question with inline buttons. You can also type or
say exactly “Yes” or “No” (with optional final punctuation). Older chats keep
ordinary text questions. During voice mode, say your answer or leave voice mode
to use the buttons. A completed reply uses the last validated question the
model asked with a question tool, if no later tool call followed it. Any other
closing words remain visible alongside that question. Forms can also present
choices and text fields. If an answer could refer to different choices or fields,
Covalent does not guess: use an unambiguous position or the form controls. A
spoken ambiguous answer prompts a clarification. For a spoken free-text form
answer, Covalent may make a separate model call to distinguish an answer from a
request for help; this can take a little longer and the interpretation may be
wrong. A short name-like answer can be accepted directly. If interpretation
fails, the words remain in the thread and the form asks for clarification.

Answers are saved with the question and survive reload. A newer message makes
an unanswered question inactive; old buttons cannot answer a different question.
If Covalent cannot tell whether an answer was sent, it shows an uncertainty
warning instead of automatically retrying. Check the conversation before giving
another instruction. Buttons do not clear an unrelated draft or its attachments.

These are **conversation answers, not tool permissions**. They cannot resolve
workspace approvals or CLI trust prompts, which retain their separate approval
process. What starts coding work remains an instruction to the model, not an
execution barrier. See the [confirmation design](docs/covalent-confirmation-widget-design.md)
for the data contract and recovery rules.

## Voice

With `OPENAI_API_KEY` set where Covalent starts, the composer gets a microphone
button and every finished reply a speaker button. The microphone records one
turn and puts its words in the composer to edit and send (OpenAI
`gpt-transcribe`). The speaker reads the reply aloud as plain sentences: no
Markdown, no URLs, and code blocks and tables replaced by a short spoken note
(OpenAI `gpt-realtime-2.1-mini`, voice `marin`). Without the key the buttons do
not appear.

**Voice mode** is the button in place of Send while the message box is empty.
It listens, sends what you say when you pause, and reads the reply aloud as it
is written; the thread shows the same conversation as text. What you say
streams to OpenAI while you say it (`gpt-live-transcribe`, through Covalent's
`/api/listen` WebSocket), so its words are ready a moment after you pause; a
turn that could not stream is sent whole, as the microphone button does. A
spoken message asks the model for a short reply without Markdown, and to search
the web only for recent or local facts, since every search adds seconds before
you hear anything; a typed message in the same chat still gets formatting and
searches as usual. Talk over a reply, or tap the circle, to stop
it: a reply still being written is cancelled. Ending voice mode lets a reply in
progress finish as text. Pauses are found in the browser by a speech detector
(Silero, through `@ricky0123/vad-web` and ONNX Runtime), whose files Covalent
serves itself under `/vad/`; voice mode loads them the first time it opens.
Use headphones if the reply's sound makes it stop itself.

The native iPhone app keeps the screen on during an active voice conversation
in the foreground, including quiet gaps. Ending voice mode restores normal
Auto-Lock. You can still lock the phone manually, and background voice behavior
is unchanged.

In a browser, voice mode keeps the screen on where the browser allows it. If
the microphone is taken away (the phone locks anyway, another app comes to the
front, or a call comes in), voice mode pauses and says so; tap the circle to
start it again.

Voice sends recordings, and the text of each reply read aloud, to OpenAI, also
in chats whose model is Claude. It is billed to the API key, apart from any
ChatGPT plan: roughly half a cent per minute dictated and three cents per minute
read aloud; voice mode's streaming transcription is billed by OpenAI as well.
Covalent stores no audio.

The key is also one re:agent can use for chat. While your ChatGPT login is
valid, chats still use the plan, but if the login lapses re:agent falls back to
the key without saying so. To make that an error instead, start Covalent with
`REAGENT_OPENAI_AUTH=chatgpt`.

## Using it from a phone

Covalent listens only on this machine's loopback address, and a phone's
browser allows the microphone only on HTTPS. Tailscale gives both without
opening Covalent to anyone else:

1. Install Tailscale on the Mac and the phone, signed in to the same account.
2. On the Mac, publish Covalent to your own devices:

   ```bash
   tailscale serve --bg 7420
   ```

   It prints an address like `https://mac.tail1234.ts.net`.
3. Start Covalent with that name allowed:

   ```bash
   COVALENT_HOSTS=mac.tail1234.ts.net cargo run --release
   ```

4. Open the address in Safari on the phone.

The phone then asks for the [access token](#signing-in), as every device does
once. The token is all that stands between Covalent and whatever can reach it,
so keep Covalent to your own devices all the same: never publish it with
`tailscale funnel`, which puts it on the public internet.

### Notifications

On **Work**, under **When should I reach you?**, choose **Turn on notifications**
on each device and allow them when the browser asks. The switches there choose
whether to send a notification when a job needs you, finishes, or runs well
over its estimate, and when its pull request is ready to merge or in trouble.
**Send a test** sends one to the device you are on; if Covalent says it was sent
and nothing appears, the device's own settings are hiding it. A job you stop
does not send a finished notification. The
page must be reached over HTTPS, or on the machine running Covalent. The
iPhone app has [notifications of its own](#notifications-on-the-iphone); without
it, open Covalent in Safari and add it to the Home Screen first.

A notification names the job and gives its question, result, or new time. A
question notification offers its first two choices as buttons; tapping it opens
the job. Messages are encrypted and sent through the push service of the
browser's maker. Covalent keeps subscriptions, preferences and its push key in
`push.db` in the data folder. Removing that file means turning notifications on
again on each device.

When one did not reach you, open `/api/push/log` on Covalent's address in a
browser that is signed in. It lists the latest 2,000 notifications, newest
first, one entry for each device: when it was sent, its job and words, whether
it went to a browser or an iPhone, and which service was asked. `accepted` says
whether that service took it, and if not, `reason` says why in the service's
words. One that was accepted and never appeared was hidden by the device. One
that is not in the list was never sent, as when its switch is off.

### The iPhone app (in progress)

`ios/` holds a native app that shows Covalent's own page, so the chat is the
same one. Voice mode alone is the app's: the page's voice button starts it, and
it keeps talking with the phone locked or another app in front, which Safari
cannot. It has run on one iPhone, with rough edges left for now. See
[the iPhone design](docs/covalent-ios-design.md).

1. Open `ios/Covalent.xcodeproj` in Xcode.
2. Under the Covalent target's Signing & Capabilities, choose your team. If
   Xcode says the bundle identifier is taken, change `local.covalent.app` to
   something of your own.
3. Connect the iPhone, choose it as the destination, and run.
4. Enter Covalent's Tailscale address and tap Connect, then sign in with the
   [access token](#signing-in).

Links to other sites, pictures opened at full size and downloads open in
Safari, which keeps its own sign-in and asks for the token once too.

The app's icon is the logo, `docs/logo.svg`, drawn at 1024 pixels on white. After
changing the logo, make the icon again with `rsvg-convert` and ImageMagick:

```bash
rsvg-convert -w 1024 -h 1024 -b white docs/logo.svg | magick png:- -alpha off ios/Covalent/Assets.xcassets/AppIcon.appiconset/icon.png
```

The browser tab's icon, `web/public/favicon.svg`, is the same mark without its
tails and is kept by hand.

With a free Apple ID the app stops opening after 7 days; run it from Xcode
again. A free Apple ID cannot sign an app with notifications either: remove Push
Notifications under Signing & Capabilities first.
The parts that need no phone are a Swift package with tests:

```bash
cd ios/CovalentVoice && swift test
```

### Notifications on the iPhone

The app's notifications are sent by Covalent straight to Apple, which takes them
only with a key from a paid Apple Developer account. Set it up once:

1. In your [Apple Developer account](https://developer.apple.com/account), under
   Certificates, Identifiers & Profiles, choose **Keys** and add one with **Apple
   Push Notifications service (APNs)**, for both sandbox and production and for
   the whole team. Download it. Apple lets you do that once.
2. Copy the file to the machine Covalent runs on, readable only by you, and keep
   its name, `AuthKey_<key ID>.p8`: Covalent reads the key ID from it.
3. Start Covalent with `COVALENT_APNS_KEY` set to the file's full path and
   `COVALENT_APNS_TEAM` to your team ID, which the account page shows under
   Membership details.
4. Run the app on the iPhone from Xcode with your paid team chosen. In the app,
   open **Work**, choose **Turn on notifications**, then **Send a test**.

The switches on **Work** are shared by all devices. Tapping a notification opens
its job. Unlike a browser's, these are not encrypted beyond the connection to
Apple, so Apple can read the job's title and the line under it.

## Files

A new chat starts with a folder, `workspaces/<name>/` in Covalent's data
folder, and its model can list, read, search, create, edit and delete files
there with re:agent's file tools. Ask for a file ("write a packing list as
Markdown", "add sunscreen to it") and the reply lists what the model did, each
call as one row while it works, folded to one line afterwards.

**Fork from here** starts an independent chat through a completed message or
reply, including the latest. It uses current instructions and tools with the
source's model, effort and server selection. The source stays as it was. Job
cards, pending questions and approvals do not transfer. A message no longer
identifiable in the model's retained history cannot be used as a fork point.

Forks share **the same live folder**. Even files uploaded after the selected
message are present. Editing or deleting a file in either chat changes it for
both. There is no snapshot or rollback. Deleting a chat removes the folder
only when no other chat, including an archived chat, still uses it.

The action is hidden on servers without re:agent's `SessionApi::fork`. The
current dependency pins predate that API; after reactor and Covalent move to
the same compatible re:agent revision, remove the temporary `reagent_fork`
build guard and enable `fork_available` in the chat list response.

The folder button in a chat's header opens the files panel beside the thread.
It lists the chat's files (the first 500, in path order), marks the ones the
latest reply created or changed, and refreshes as a reply works. Clicking a
file shows it: pictures as pictures, text files up to 1 MiB as plain text, and
anything else as a name and size to download. Every file has a download
button, and a row in a reply's activity opens its file in the panel. Files are
never shown as web pages: HTML appears as text, and a file fetched directly is
a download, so a file the model wrote can never run as part of Covalent.

To bring your own files, click the paperclip, drop files onto the chat, or
paste (a screenshot, or files copied in Finder). They upload when you send, up
to 10 per message and 20 MB each, into the chat's folder under their own names;
a name already taken gets a number (`photo-2.jpg`), so an upload never replaces
a file. The model is told which files came with the message and opens them
with its tools: it reads and edits text files, looks at pictures, and edits a
picture by making a new one from it, keeping the original. The model's picture
tool accepts still PNG, JPEG and WebP; other formats such as GIF or BMP can be
stored and viewed in the page but need conversion before the model can inspect
them. Office files can be stored and downloaded but not read.

New chats can read attached PDFs (up to five numbered pages per call, 8 KiB
of text per page). On Linux install `poppler-utils` and `util-linux` for
`pdfinfo`, `pdftotext`, `pdftoppm` and `prlimit`. Keep these packages updated.
For scans and diagrams, the assistant can save a page as a new PNG in the
chat folder and inspect it with `view_image` when available. There is no OCR
service. Encrypted PDFs need an unlocked copy. Existing chats retain the
instructions and tools they opened with; start a new chat or fork one to get PDF tools.

A chat cannot run programs or commands itself (coding sessions can; see below),
and its file tools stay inside its own folder. One reply can make at most 40
tool calls in 30 model requests. If a reply hits a limit or another error leaves
the chat unable to continue, the next message first summarizes the model's
history to recover it. The visible thread and files stay intact, but the model
remembers earlier turns only as the summary describes them; summarizing also
uses a model request. If recovery fails, the message is not sent and you can
try again. Web search stays on, so a chat that has read a file could put its
text into a search query. Archiving a chat keeps its folder.
Chats created before folders existed keep working as they did, without files.

Covalent answers only requests addressed to this machine (`127.0.0.1`,
`localhost` or `[::1]`) or to a name in `COVALENT_HOSTS`, refuses a request a
browser sends from another site, and of the rest answers only those that carry
the [access token](#signing-in).

## Images

With `OPENAI_API_KEY` set where Covalent starts, new chats can make images. Ask
for a picture and the chat model calls re:agent's `generate_image` tool; a
"Creating image…" tile shows while it works, usually 15 to 25 seconds, and the
image then sits above a short reply. Click it to open it at full size, or use
the download button. It works in OpenAI and Claude chats alike; an OpenAI model
also sees a small copy of what it made, a Claude model is only told it was made.

Images are saved as PNG files in the chat's folder. Each
one costs about four cents on the API key, apart from any ChatGPT plan. The
image prompt goes to OpenAI, also in chats whose model is Claude. Pictures made
before chats had folders stay in `images/` in the data folder.

## Coding sessions

New chats can start and control coding work on this machine, typed or spoken:
"fix the flaky auth test in my-app", "how's it going?", "ask it why it changed
the retry count", "stop it".
The chat coordinates the work. By default the work is done by
a **re:agent session**: an ordinary re:agent Session in its own git worktree, on
a branch named after the session, run by reactor in a process of its own
(`covalent reactor-seat`), so it keeps going after the reply and through a
restart of Covalent. With Covalent down, a turn goes on for up to a day.

You don't need to choose a backend, model or effort. Unless you explicitly
request [Claude Code](#claude-code), the chat uses re:agent. Its read-only
`reagent_settings` tool checks the same configuration as `reagent serve`:

- A requested model overrides `REAGENT_MODEL` in **Covalent's environment**.
  If neither is set, re:agent uses its provider default, not the chat picker,
  `COVALENT_MODEL` or `COVALENT_EFFORT`.
- A requested effort applies to the resolved model. If omitted, the CLI's
  `auto` setting uses that model's catalog default. There is no separate
  effort environment variable in the pinned CLI.
- Covalent requires a catalog model, a supported effort and usable provider
  configuration. If those checks fail, it reports the problem rather than
  switching models or backends.

Claude Opus 5.6 (`claude-opus-5-6`) and Sonnet 5.6 (`claude-sonnet-5-6`)
require a re:agent build with those entries in its catalog. The same catalog
feeds the chat model picker and the re:agent session settings; Covalent won't
offer either model with an older build. Both use `low`, `medium`, `high`,
`xhigh` or `max`, with `medium` as their own default. This does not change the
default model or the settings of existing sessions. See Anthropic's [model
IDs](https://platform.claude.com/docs/en/about-claude/models/overview) and
[effort levels](https://platform.claude.com/docs/en/build-with-claude/effort).

Work starts as soon as you ask for it, typed or spoken, with no confirmation:
it stays on its own branch, and you can stop it. The chat asks first only when
it cannot tell which repository you mean or what the task is. Unless you ask
for a pull request, the session commits on its branch without pushing, and it
never merges. The chat does not turn a follow-up into a new session.

Each piece of work is a **job**, shown as a card under the reply that started
it: what you asked for, what the session is doing, and a Stop button. When the
work ends, the card says what you got and how the session knows, and beside that
what Covalent read on the branch itself: commits, whether it is pushed, and its
pull request. The card is drawn from Covalent's own record, so it stays current
without the chat asking the session anything, and after a restart. A session
that never reports, or was started before the job tools existed, still shows
its latest tool call and the first lines of its final reply.

A session has one card, which lasts as long as the work does. Whatever you
ask of the session next, such as opening a pull request or fixing a check, goes
on in the same card, which moves under the reply that asked for it. It keeps its
title, says what the current step is, and folds the earlier steps and their
results. You can also ask from another chat: the card stays in the chat it began
in, how the work ends is told there, and the reply that passed it on has a link,
**Passed on to** and the job's title. A card is over when its pull request is
merged or closed, or when you press **Dismiss**; more work in its session brings
it back. Until then it is listed above the message box whenever the card itself
is out of sight. Cards that an older version gave one session in several chats
become one when Covalent starts, in the chat of the first, with the steps of all.

Covalent watches pull requests itself, so no session has to stay up for them.
It reads each from GitHub with `gh` about twice a minute, whether or not the
session is working and also after a restart, and the card says how it stands:
checks running or failed, ready to merge, merged. You are notified when it is
ready or a check failed, and again for each new commit. GitHub shows checks only
some seconds after a push, so a pull request is not called ready before its
checks have started and passed. If two minutes go by without any, Covalent
counts it as one without checks.

A job can ask when a choice is yours. Answer with a button on its card, on
**Work**, on the job's own page, or from a notification; you can also choose
**Something else** and write your own answer. In a new chat you can type or say
the answer there instead. Chats opened before this was added keep their old
tools, so use the buttons there. The question stays open while you chat, and
several jobs can each have one; if your answer could go to more than one, name
the session. The session can keep doing independent work while it waits, or
resume the same job when you answer. Only one answer counts across devices.

When the session counts comparable steps and enough have finished, Covalent
uses their actual durations to show a range of time left. Without a sound basis
for an estimate it shows the count, or says it is too early to guess, rather
than making one up. It says when the work is taking longer than expected. A job
can also show charts of attempts or comparisons, and lists of items and their
states, as the session reports them.

**See the work** opens the job's page, with its question, charts and lists,
history, and **Show code** for changes in its worktree. The field **Steer it,
or ask why** sends the session a message; if the job has ended, the message
starts its next step. **Work** shows
the same cards from all unarchived chats, and those of an archived chat that
another chat gave more to do: first what needs you, then what is
running, then what is still open, with finished work beside them. You can answer,
steer, stop, merge and dismiss there. A job needs you when it asks something, or
when its session is at rest and its pull request is ready to merge, has a failed
check or conflicts, or got a review that asks for changes. What you type under
**What else needs doing?** is new work: the first reply to it cannot give it to
a session that is there already.

**Merge** appears on a card once GitHub says its pull request is ready, and asks
once more before it merges. Covalent checks again first and refuses if there are
new commits or it is no longer ready; while GitHub is still working out whether
it can be merged, Covalent waits up to 15 seconds for the answer. It merges the
way the repository does by default (merge, squash or rebase), or another way if
the repository does not allow that one. The card is over as soon as GitHub took
the merge. If GitHub refuses, the card stays open and says why.

Sessions can report through `job_update` and `job_finish`, ask with `job_ask`,
and share charts and lists with `job_chart` and `job_items`.

For an already-approved coding session, user-requested follow-ups execute
directly: `session_send` for more instructions or an answer, `session_ask` for
a question to the agent, and `session_status` or `session_read` for progress
and history. There is no new read-back, permission request or
`show_confirmation`; the session keeps its existing settings. The chat only
clarifies the target if it is ambiguous. A message reaches a working session
mid-turn, once its current tool calls finish, whichever chat it comes from. The
chat stops a session only when you ask, and then at once. A re:agent session's
request to work in another folder is answered in its [live view](#watching-a-reagent-session-live),
not through `show_confirmation`.

Instructions and tool declarations are saved when a chat opens, so existing
chats keep their old behavior: one from before cards still asks before starting
and stopping work, though its work gets cards too, and one from before Covalent
watched pull requests may still ask a session to. A new chat can target an
existing coding session.

Besides `reagent_settings`, the chat has `repo_find` and `repo_clone` (through
`gh`), `session_start`, `session_list`, `session_status`, `session_read`,
`session_send`, `session_ask`, `session_stop` and `job_answer`. For a progress
check, the chat can read the session's status and git facts without messaging
the agent.

Clones live in `repos/<owner>/<name>/` and worktrees in
`worktrees/<owner>/<repo>/<name>/` in
Covalent's data folder. reactor keeps its own state in `reactor/` there, with
each session process's log in `reactor/logs/`. Only one Covalent can use a data
folder at a time.
Nothing outside those folders is cloned into or branched from. Sessions started
in a terminal with re:agent appear in the list too. They can be read at any time,
and sent to once the terminal no longer has them open; the first message hands
them to reactor.

A session's process exits after ten minutes with nothing to do; the next message or question
starts it again. When a coding turn ends, the chat that has the session's card
records a short notice, whichever chat asked for the turn (stopped
turns are silent). The thread shows it only where no card does, or as a line
pointing back to the card once the chat has moved on. Agents are asked to lead
with a summary of changes and checks, then a `Next:` line suggesting one step
or asking for a decision. The notice excerpts that report; it doesn't verify
success. The chat may briefly mention it after a later answer if relevant.
Apart from optional push notifications, nothing sends a message or starts
speaking on its own. Only notices
that fit the turn's context are offered; notices too long ever to fit are
shortened for the model and marked as such, while the full notice remains in
the thread. They stop being pending once that reply finishes normally, whether
or not it mentions them. Recorded notices survive
a restart, and Covalent goes on watching the turns that had not ended.

In the web sidebar, a pulsing ring means the chat has a coding turn in progress.
A solid dot means there is a finished coding reply you haven't viewed. If both
apply, the ring takes precedence. Open **Full reply** on the card, or **View
coding reply** on an older notice, to see the reply; just opening the chat or seeing the notice doesn't mark it read.
The browser remembers which replies you've viewed across reloads, independently
of the notices offered to the chat's model. Read state is specific to the browser;
older notices that only stored a summary don't get a dot.

re:agent coding sessions use the same credentials as chats: OpenAI models the ChatGPT
plan first and `OPENAI_API_KEY` second, Claude models `ANTHROPIC_API_KEY`.
They can open pull requests when asked and never merge. They are not
isolated: a session runs commands as you, with your git and `gh` credentials,
and any device signed in to Covalent can start one. Their spend is not capped
by Covalent; `session_status` reports tokens used.

### Watching a re:agent session live

In a thread, a reply whose `session_start` or `session_send` reached a re:agent
session Covalent started on this computer shows a small terminal icon beside
its folded list of actions, one per session (named for the session when there
are several), and on that row when the list is open. It opens a **live view**
of that same session in a new browser tab, at `/s/<session id>`: its
transcript, what it is doing now and its reply as it is written, a box to send
it a message, and its workspace requests to answer. It is not a terminal: there is no shell and no second agent, only the session
itself. The icon is not shown in the iPhone app, for Claude Code sessions, for
sessions started in a terminal, or on rows recorded before the view existed;
the server checks every request against the same rule and answers anything
else with 404.

A re:agent session asks before working in a folder outside its worktree. While
a view is open, Covalent holds the session's one consent slot and relays your
**Allow** or **Deny** for that exact request; re:agent decides whether the
answer counts, and the view shows only what the session then reports. When two
tabs answer at once, one answer wins and the other tab is told it was already
decided; an old request's buttons can never answer a newer one. Allowing does
not create a missing folder or lift read-only or planning restrictions.

Limits:

- Requests are only asked while a view is open. With none open, a session that
  needs another folder is refused at once, as before.
- A request waits at most five minutes, then is refused.
- An approval lasts only for that session process's life. After it idles out
  and starts again, the agent may ask again.
- An open view does not keep the session's process from idling out. The view then
  shows the saved history, and a message starts the session again.
- A message sent from the view to a working session waits for its current
  turn. Turns started from the view send no notice to a chat and show no
  sidebar ring.
- A session process started by a Covalent from before this view can be watched
  and messaged, but its requests cannot be answered until it restarts.

### Claude Code

Install Anthropic's Claude Code yourself and sign in to it with your plan, under
the OS account that runs Covalent. Covalent uses the `claude` on its `PATH`, or
the program `COVALENT_CLAUDE_CODE` names. It never installs Claude Code or signs
in for you. Covalent's own API keys and secrets, and proxy settings, are kept from
the session, so it runs on the plan you signed in to; keys your project uses, and
Go's `GOPROXY`, still reach it. Covalent does not check
which plan that is or how much of it is left. A turn that hits the plan's limit
ends with a notice that says so.

In a **new chat**, ask for Claude Code by name: "use Claude Code to fix the login
test". Asking for a Claude model alone does not select it. The chat reads the
plan back as for any session. Without a model or effort from you it runs `opus`
at Claude Code's default effort. You can name `fable`, `opus`, `sonnet` or
`haiku` for the newest of a family, or a full Claude model ID, and an effort of
`low`, `medium`, `high`, `xhigh` or `max`. The chat model picker does not apply.

From then on it works like a re:agent session: a notice when a turn ends, status,
history, follow-ups that wait for the turn in progress, questions that do not
interrupt it, and stopping. There are a few differences:

- **No live view.** `session_status` gives the command that opens the session in
  a terminal once its process has ended (`claude --resume <id>`). Leave the
  terminal before sending it a message from a chat again.
- **Permissions.** It runs with Claude Code's permission prompts bypassed, since
  nobody is there to answer them. Like a re:agent session, it is not sandboxed: it
  runs commands as you. It reads the settings in the repository, not your own
  user settings for Claude Code.
- **Questions.** `session_ask` asks a copy of the session that has no tools and
  is never saved. Each question reads the session's whole context again.

Sessions an earlier Covalent ran as `claude --bg` are carried over when Covalent
starts, under the same names; one whose process still runs is carried over at the
next start after it ends. The agent remembers its earlier work, but
`session_read` and `session_status` show only what came after.

Existing chats keep their saved instructions and tools: one that predates Claude
Code cannot reach its sessions. If Covalent cannot verify a saved tool schema, it
refuses to change coding sessions rather than guess a backend.

## Models and archiving

The model picker offers the catalog models whose provider has credentials
here, as a grid: a tab for each provider, a row for each model family and a
column for each reasoning effort, so one press picks a model and how hard it
thinks. A family with several versions shows its newest; pressing the version
steps to the older ones. The heavier ring marks the effort a model runs at
unless you choose another, and a model that takes no effort setting has one
"standard" cell.

A new chat uses the model and effort picked before its first message, or
GPT-6 Sol when none was: it starts answering seconds sooner than 6.1 Sol,
which voice mode feels most. The page remembers your last pick; switching an
existing chat carries its history over to the new model, and the request after
any change of model or effort is billed without the prompt cache. A ChatGPT
plan does not serve every catalog model; a model it refuses fails on the first
reply. Gemini models are not offered yet, even with a Gemini key: every chat
here can search the web, and re:agent cannot send a Gemini request with web
search on.

Archiving a chat removes it from Covalent and releases its Session, so it can
be continued in a terminal with `reagent --resume ID` (shown when you archive).
Covalent does not reopen archived chats.

## Checking changes

```bash
cargo fmt --check && cargo test
```

```bash
cd web && npm run typecheck && npm test
```

The Rust tests run offline with scripted re:agent Sessions, fake providers and
a temporary HOME. `tests/bugs` drives the real program over HTTP, one file per bug
that was fixed. `npm test` runs voice mode's turn-taking rules with Node's
built-in test runner; check the rest of the frontend in a browser against the
running binary.

## Developing against a local re:agent

`Cargo.toml` pins re:agent to a pushed revision. To build against a sibling
checkout instead, add an untracked `.cargo/config.toml`:

```toml
[patch."https://github.com/satmihir/re-agent"]
reagent = { path = "../re-agent/rust" }
```

The plan this was built from is in
[`docs/covalent-skeleton-plan.md`](docs/covalent-skeleton-plan.md).
