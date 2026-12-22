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
  keeps going after the reply, and survives a restart of Covalent. "What are my
  sessions doing?" tells you what git shows, not only what the agent says it
  did. The agent is [re:agent](https://github.com/satmihir/re-agent), which is
  built in, or Claude Code if you have it installed.
- **Pick the model for each chat.** OpenAI and Claude models, each with its
  reasoning effort, from one grid, on a ChatGPT plan or your own API keys.
  Switch in the middle of a chat and the history comes along.
- **Work with files and pictures.** Every chat has a folder of its own. Drop
  files in, and the model reads and edits them, looks at pictures, and, with
  an OpenAI key, makes new ones.
- **Search the web**, with the pages it used listed under the reply.
- **Keep it yours.** One program, one data folder, on your machine. Your chats
  and files stay there. Covalent sends what the model or voice needs to the
  provider you chose. If you opt in to [MCP tools](#lan-mcp-tools), tool
  metadata and results, including image previews, can also reach the model provider.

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
- [Claude Code](#claude-code): point Covalent at the CLI you installed.

## Before you reach it from anywhere else

Covalent listens only on its own machine. Getting to it from your phone means
putting something in front of it, and then these matter:

- **The access token is the only lock.** Whoever has it can read every chat
  and its files, and can start coding sessions.
- **Coding sessions are not sandboxed.** A session runs commands as you, with
  your git and `gh` credentials. The chat reads the task back and waits for
  your yes before starting one, but that is the model following its
  instructions, not a barrier.
- **Spending is not capped.** Check the model and effort in the read-back.
- **Keep it to your own devices.** [Tailscale Serve](#using-it-from-a-phone)
  does that. Never put it on the public internet.
- **Voice goes to OpenAI:** what you say, and the text of each reply read
  aloud, also in chats whose model is Claude.

## How it's built

The backend is one Rust binary that embeds re:agent as a library through its
Session API; the frontend is a small React app it serves. Each chat is a
re:agent Session. Covalent keeps the displayed transcript and titles in its
own SQLite file. New chats can ask questions through fixed, voice-accessible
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
| `REAGENT_MODEL` | re:agent's provider default | CLI model for new re:agent coding sessions unless overridden. Also applies wherever chats or titles defer to re:agent. |
| `COVALENT_CLAUDE_CODE` | unset | Absolute path to a user-installed Claude Code executable. Setting it opts in to the [Claude Code backend](#claude-code). |
| `COVALENT_HOSTS` | none | Extra host names to answer to, separated by commas, such as a Tailscale name. |
| `COVALENT_MCP_SERVERS` | unset | Comma-separated re:agent MCP server aliases for discovery in regular chat threads. |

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
provider. Covalent privately caches validated image previews on the server
running Covalent and can send them to an image-capable model, including in
later turns that retain the result. This does not require image generation.

If a reply warns that the server may have acted,
check the remote state before asking Covalent to try again. Covalent does not
retry an uncertain call.

## Signing in

Covalent makes a random access token the first time it starts and keeps it in
its data folder as `token`, readable only by you. Print it with:

```bash
./target/release/covalent token
```

A browser asks for it once and then remembers for a year, in a cookie the page's
scripts cannot read. Any other client sends it with each request as
`Authorization: Bearer <token>`. Every request needs it, including ones from
this machine: behind a proxy, every request looks like one of those.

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
never see them, and the free text fields are capped at 4000 bytes each. If
re:agent compacts a very long chat, the personalization survives only as its
summary keeps it.

## Web search

New chats can search the web through the provider's hosted search (re:agent's
`web_search` option). While a search runs the reply shows "Searching the web…";
a finished reply lists the pages it cites under the text. Title requests never
search. Chats created before search was added keep their saved setting.

## Conversation confirmations

New chats can ask a Yes/No question with inline buttons. You can also type or
say exactly “Yes” or “No” (with optional final punctuation). Older chats keep
ordinary text questions. During voice mode, say your answer or leave voice mode
to use the buttons.

Answers are saved with the question and survive reload. A newer message makes
an unanswered question inactive; old buttons cannot answer a different question.
If Covalent cannot tell whether an answer was sent, it shows an uncertainty
warning instead of automatically retrying. Check the conversation before giving
another instruction. Buttons do not clear an unrelated draft or its attachments.

These are **conversation answers, not tool permissions**. They cannot resolve
workspace approvals or CLI trust prompts, which retain their separate approval
process. The coding-task read-back remains an instruction to the model, not an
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

While voice mode is open it keeps the screen on, where the browser allows it,
so a phone does not lock mid-conversation. If the microphone is taken away (the
phone locks anyway, another app comes to the front, or a call comes in), voice
mode pauses and says so; tap the circle to start it again.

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
again. The parts that need no phone are a Swift package with tests:

```bash
cd ios/CovalentVoice && swift test
```

## Files

Each new chat has a folder of its own, `workspaces/<name>/` in Covalent's data
folder, and its model can list, read, search, create, edit and delete files
there with re:agent's file tools. Ask for a file ("write a packing list as
Markdown", "add sunscreen to it") and the reply lists what the model did, each
call as one row while it works, folded to one line afterwards.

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
picture by making a new one from it, keeping the original. It cannot read PDF
or Office files; those can still be stored and downloaded.

A chat cannot run programs or commands itself (coding sessions can; see below),
and its file tools stay inside its own folder. One reply can make at most 40 tool calls in 30 model requests. Web
search stays on, so a chat that has read a file could put its text into a
search query. Folders are never deleted, including when a chat is archived.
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

Images are saved as PNG files in the chat's folder and are never deleted. Each
one costs about four cents on the API key, apart from any ChatGPT plan. The
image prompt goes to OpenAI, also in chats whose model is Claude. Pictures made
before chats had folders stay in `images/` in the data folder.

## Coding sessions

New chats can start and control coding work on this machine, typed or spoken:
"fix the flaky auth test in my-app", "how's it going?", "ask it why it changed
the retry count", "stop it".
The chat coordinates the work. By default the work is done by
a **re:agent session**: an ordinary re:agent Session in its own git worktree, on
a branch named after the session, running as `covalent reagent serve` in a
process of its own, so it keeps going after the reply and through a restart of
Covalent.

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
  switching models or backends. Claude Code still needs its own explicit
  model and effort.

Claude Opus 5.6 (`claude-opus-5-6`) and Sonnet 5.6 (`claude-sonnet-5-6`)
require a re:agent build with those entries in its catalog. The same catalog
feeds the chat model picker and the re:agent session settings; Covalent won't
offer either model with an older build. Both use `low`, `medium`, `high`,
`xhigh` or `max`, with `medium` as their own default. This does not change the
default model or the settings of existing sessions. See Anthropic's [model
IDs](https://platform.claude.com/docs/en/about-claude/models/overview) and
[effort levels](https://platform.claude.com/docs/en/build-with-claude/effort).

Before starting, the chat clarifies the repository if necessary, proposes a
branch and reads back the backend, repository, branch, resolved model and
effort, task and pull request decision. Confirm to start or correct the plan.
Unless you ask for a pull request, the plan is to commit on the branch without
pushing. A new session, branch, repository, backend, model or effort needs a
new start read-back and confirmation; the chat does not turn a follow-up into
a new session.

For an already-approved coding session, user-requested follow-ups execute
directly: `session_send` for more instructions or an answer, `session_ask` for
a question to the agent, and `session_status` or `session_read` for progress
and history. There is no new read-back, permission request or
`show_confirmation`; the session keeps its existing settings. The chat only
clarifies the target if it is ambiguous. A working re:agent session queues
messages; a working Claude Code session refuses them. The chat does not stop
working sessions automatically: stopping requires your request and confirmation,
and it must verify the stop before sending an immediate redirect. Trust and
permission prompts remain separate; review Claude Code's prompts in the terminal,
not through `show_confirmation`.

Instructions and tool declarations are saved when a chat opens, so existing
chats keep their old behavior. Use a new chat for this follow-up policy; it can
target an existing approved coding session.

Besides `reagent_settings`, the chat has `repo_find` and `repo_clone` (through
`gh`), `session_start`, `session_list`, `session_status`, `session_read`,
`session_send`, `session_ask` and `session_stop`. For a progress check, the chat
can read the session's status and git facts without messaging the agent.

Clones live in `repos/<owner>/<name>/` and worktrees in
`worktrees/<owner>/<repo>/<name>/` in
Covalent's data folder, and each session process logs to `coding-logs/`.
Nothing outside those folders is cloned into or branched from. Sessions started
in a terminal appear in the list too, and can be read but not sent to while the
terminal has them open.

A re:agent session's process listens on a Unix socket in its session folder
and exits after ten minutes with nothing to do; the next message or question
starts it again. When a coding turn ends, the chat that issued that particular
turn shows a short notice (stopped turns are silent). Agents are asked to lead
with a summary of changes and checks, then a `Next:` line suggesting one step
or asking for a decision. The notice excerpts that report; it doesn't verify
success. The chat may briefly mention it after a later answer if relevant.
Nothing sends a message or starts speaking on its own. Only notices
that fit the turn's context are offered; they stop being pending once that reply
finishes normally, whether or not it mentions them. Recorded notices survive
a restart, but Covalent forgets which unobserved turns it was watching.

In the web sidebar, a pulsing ring means the chat has a coding turn in progress.
A solid dot means there is a finished coding reply you haven't viewed. If both
apply, the ring takes precedence. Open **View coding reply** on the turn's notice
to see the reply; just opening the chat or seeing the notice doesn't mark it read.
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
- An open view keeps the session's process from idling out.
- A message sent from the view to a working session waits for its current
  turn. Turns started from the view send no notice to a chat and show no
  sidebar ring.
- A session process started by a Covalent from before this view can be watched
  and messaged, but its requests cannot be answered until it restarts.

### Claude Code

Install Anthropic's Claude Code CLI yourself and sign in to it directly with an
eligible Anthropic subscription under the same OS account that runs Covalent.
Start Covalent with `COVALENT_CLAUDE_CODE` set to the executable's absolute
path, for example `COVALENT_CLAUDE_CODE=/Users/me/.local/bin/claude`. Covalent
never installs the CLI or signs in on your behalf. Preflight checks the CLI's
capabilities and requires its auth status to report an eligible first-party
subscription with no conflicting settings. Auth status and background dispatch
are separate CLI processes. Login state can change between them; Covalent
cannot guarantee the active account, provider, or quota at dispatch. Covalent
supplies no API key, proxy, alternate provider, billing fallback, or re:agent
fallback. The child process
starts with a clean environment and receives only the trusted home, fixed
system tool search path, and locale. Covalent refuses unverifiable settings
such as settings-supplied environment variables and credential helpers; it
does not edit them.

In a **new chat**, explicitly ask to use Claude Code for a coding task. Asking
for a Claude model alone does not select this backend. The chat confirms the
backend, repository, branch, model, effort, task and pull request intent before
starting. Claude Code has its own model names: `fable`, `opus`, `sonnet` or
`haiku` for the newest of a family, or a full Claude model ID. To pin Opus or
Sonnet to 5.6, choose `claude-opus-5-6` or `claude-sonnet-5-6` explicitly with
[any of the five effort levels](https://code.claude.com/docs/en/model-config#adjust-effort-level):
`low`, `medium`, `high`, `xhigh` or `max`. Those models require [Claude Code
2.1.354 or later](https://code.claude.com/docs/en/model-config). The chat model
picker and re:agent catalog do not apply. The session's commands run with the
`PATH` Covalent itself was started with, as re:agent sessions' commands do.
Existing chats keep their saved instructions and tool schemas. A chat that predates
this backend cannot discover or control its sessions, and one opened before
follow-ups were supported still believes they are not; use a new chat. If
Covalent cannot verify a saved tool schema, it refuses coding-session changes
rather than choosing a backend by name.

If Claude Code requires the worktree to be trusted, Covalent reports its exact
path. Open Claude Code interactively in that directory and review the trust
prompt yourself. After approving it, ask to retry the same repository, branch
name, exact task brief, model and effort. The reservation only admits that
same brief; a changed brief requires confirming a new branch. Do not change the
branch in the existing worktree or blindly retry an uncertain start. A
reservation made before an update that changed what a brief records can be
observed, not retried.

A Claude Code session works like a re:agent one from the chat:

- **Notices.** When its turn ends, the chat that started or last messaged it
  gets a notice with its reply, and the sidebar shows it working until then.
  Claude Code calls a session working until background work it started has
  ended too, so a session that leaves a command running sends no notice.
- **Status and history.** `session_status` gives its state, latest reply,
  recent tool calls, tokens, pull request links and git facts, and the command
  that opens the live session in a terminal on that computer
  (`claude attach <id>`). `session_read` pages back through its history.
  Both read the transcript Claude Code keeps under `~/.claude/projects`, whose
  format Anthropic documents as internal: an update to the CLI can leave these
  empty until Covalent catches up. Nothing in it is redacted, as with re:agent
  sessions, and what a chat reads stays in that chat's checkpoint. It is the
  session's own account; check the git facts before claiming changes were
  committed, pushed or opened as a pull request.
- **Follow-ups.** `session_send` gives it another message. Claude Code
  continues a session under its own ID only once its process has stopped, so
  Covalent stops an idle session's process first. It cannot hold a message for
  a working session: that is refused, not a reason to stop it automatically.
  An immediate redirect requires your request and confirmation to stop, then
  verification that it stopped before sending again.
- **Questions.** `session_ask` asks a copy of the session that has no tools and
  is never saved, so the session is not interrupted and never sees the
  question. Each question reads the session's whole context again.
- **Needing you.** A session that asks something only you can answer shows as
  `needs_input` and sends a notice; answer it with `session_send`. A permission
  prompt can only be answered in the terminal.
- **Stopping.** Only on your request and after confirmation, `session_stop`
  stops its process and keeps its conversation; a later `session_send`
  continues it. An uncertain stop is not verification that it stopped.

An unresolved start, follow-up or stop means Covalent cannot determine the
outcome, not that it happened or did not. Check locally before taking further
action; Covalent does not replay unresolved work. Covalent checks inventory
twice before a stop and refuses a changed or ambiguous short ID. The CLI
provides no atomic verify-and-stop operation, so a race remains after the last
pre-dispatch observation. Do not make simultaneous changes to the same session
directly in Claude Code. Cancellation observed before dispatch prevents the
stop; it cannot undo a dispatched stop. An exit code of zero without
corroborating inventory still leaves the stop unresolved.

The worktree is not a sandbox. Claude Code runs as your OS user using its own
permissions and policies, subject to your account's eligibility, limits, and
billing. This is not a guarantee of zero charges or a Covalent spending cap.
This local experiment does not establish that redistribution or a hosted
integration is permitted, or that usage counts against any particular quota.
Broader release requires an independent product-policy and billing review.
Covalent does not bypass Claude Code's trust or permission checks. Requesting a
pull request is an instruction to the CLI, not authorization to merge or a
git-level enforcement mechanism. Review the branch and any pull request yourself.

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
a temporary HOME. `npm test` runs voice mode's turn-taking rules with Node's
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
