//! What a regression test uses to run the real covalent: the program itself, on a data folder and a HOME of
//! its own, against a scripted model on this machine, spoken to over its HTTP API as a browser would.
//! `tests/a_reply.rs` shows its use.
#![allow(dead_code)]

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// One answer of the scripted model.
#[derive(Clone)]
pub enum Reply {
    /// The final text of a turn.
    Text(String),
    /// Tool calls: names and arguments. The next reply answers the request that carries their results.
    Calls(Vec<(String, Value)>),
    /// Server-sent events exactly as given, each a JSON object with its `type`, then the end of the stream.
    Events(Vec<Value>),
    /// An HTTP error with this status and body.
    Error(u16, String),
    /// Some text, then nothing more until the client goes away.
    Hold(String),
}

impl Reply {
    pub fn text(text: &str) -> Reply {
        Reply::Text(text.into())
    }

    pub fn call(name: &str, arguments: Value) -> Reply {
        Reply::Calls(vec![(name.into(), arguments)])
    }
}

/// The scripted model: it answers chat requests in order with the replies it was given, then with "Done.",
/// and requests for a title with "A title". It keeps every chat request it got.
#[derive(Default)]
pub struct Model {
    replies: Mutex<VecDeque<Reply>>,
    title_replies: Mutex<VecDeque<Reply>>,
    requests: Mutex<Vec<Value>>,
    title_requests: Mutex<Vec<Value>>,
    hold_titles: std::sync::atomic::AtomicBool,
    evidence_replies: Mutex<VecDeque<Reply>>,
    notes_replies: Mutex<VecDeque<Reply>>,
    notes_requests: Mutex<Vec<Value>>,
}

impl Model {
    pub fn push(&self, reply: Reply) {
        self.replies.lock().unwrap().push_back(reply);
    }

    /// Script the next title independently of chat replies.
    pub fn push_title(&self, text: &str) {
        self.title_replies
            .lock()
            .unwrap()
            .push_back(Reply::text(text));
    }

    /// Script what the next message is found to say about the user; without this, nothing.
    pub fn push_evidence(&self, observed: Value) {
        let reply = Reply::text(&observed.to_string());
        self.evidence_replies.lock().unwrap().push_back(reply);
    }

    /// Script what is noted of the next quiet chat; without this, nothing.
    pub fn push_notes(&self, reply: &str) {
        self.notes_replies
            .lock()
            .unwrap()
            .push_back(Reply::text(reply));
    }

    /// The bodies of the requests for notes so far.
    pub fn notes_requests(&self) -> Vec<Value> {
        self.notes_requests.lock().unwrap().clone()
    }

    /// The bodies of the chat requests so far, titles, evidence and notes left out.
    pub fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }

    /// Hold title responses until released; record their input independently of chat turns.
    pub fn hold_titles(&self, hold: bool) {
        self.hold_titles
            .store(hold, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn title_requests(&self) -> Vec<Value> {
        self.title_requests.lock().unwrap().clone()
    }

    fn serve(self: Arc<Self>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let model = self.clone();
                std::thread::spawn(move || model.answer(stream));
            }
        });
        base
    }

    fn answer(&self, mut stream: TcpStream) -> Option<()> {
        let (mut head, mut byte) = (vec![], [0]);
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).ok()?;
            head.push(byte[0]);
        }
        let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
        let length = head
            .lines()
            .find_map(|l| l.strip_prefix("content-length:")?.trim().parse().ok())
            .unwrap_or(0);
        let mut body = vec![0; length];
        stream.read_exact(&mut body).ok()?;
        let body = with_instructions(serde_json::from_slice(&body).unwrap_or(Value::Null));
        let instructions = instructions_of(&body);
        let title = instructions.contains("titles");
        let evidence = instructions.contains("keep notes on lasting facts");
        let notes = instructions.contains("keep notes about a user");
        let reply = if notes {
            self.notes_requests.lock().unwrap().push(body.clone());
            let next = self.notes_replies.lock().unwrap().pop_front();
            next.unwrap_or(Reply::text("{}"))
        } else if evidence {
            let next = self.evidence_replies.lock().unwrap().pop_front();
            next.unwrap_or(Reply::text("{}"))
        } else if title {
            self.title_requests.lock().unwrap().push(body.clone());
            while self.hold_titles.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
            self.title_replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or(Reply::text("A title"))
        } else {
            self.requests.lock().unwrap().push(body.clone());
            let next = self.replies.lock().unwrap().pop_front();
            next.unwrap_or(Reply::text("Done."))
        };
        if let Reply::Error(status, text) = reply {
            let size = text.len();
            let head = format!("HTTP/1.1 {status} Error\r\nContent-Type: application/json\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n{text}");
            return stream.write_all(head.as_bytes()).ok();
        }
        let head =
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
        stream.write_all(head.as_bytes()).ok()?;
        let mut send = |event: Value| {
            let kind = event["type"].as_str().unwrap_or("message").to_owned();
            write!(stream, "event: {kind}\ndata: {event}\n\n").ok()?;
            stream.flush().ok()
        };
        let delta = |text: &str| json!({"type": "response.output_text.delta", "output_index": 0, "content_index": 0, "delta": text});
        let completed = |output: Value| {
            json!({"type": "response.completed", "response": {"id": "fixture", "status": "completed",
                "model": body["model"], "output": output, "usage": {"input_tokens": 5, "output_tokens": 2}}})
        };
        match reply {
            Reply::Text(text) => {
                send(delta(&text))?;
                send(completed(json!([{"type": "message", "role": "assistant",
                    "content": [{"type": "output_text", "text": text, "annotations": []}]}])))
            }
            Reply::Calls(calls) => {
                static NEXT: std::sync::atomic::AtomicUsize =
                    std::sync::atomic::AtomicUsize::new(1);
                let output: Vec<Value> = calls
                    .iter()
                    .map(|(name, arguments)| {
                        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        json!({"type": "function_call", "id": format!("fc_{n}"), "call_id": format!("call_{n}"),
                            "name": name, "arguments": arguments.to_string(), "status": "completed"})
                    })
                    .collect();
                send(completed(json!(output)))
            }
            Reply::Events(events) => events.into_iter().try_for_each(send),
            Reply::Hold(text) => {
                send(delta(&text))?;
                while send(json!({"type": "keepalive"})).is_some() {
                    std::thread::sleep(Duration::from_millis(50));
                }
                None
            }
            Reply::Error(..) => unreachable!(),
        }
    }
}

/// Instructions_of reads a model request's instructions, which re:agent sends to OpenAI as the
/// first, developer, input message and to other providers as their own field.
pub fn instructions_of(body: &Value) -> String {
    if let Some(text) = body["instructions"].as_str() {
        return text.to_owned();
    }
    let first = &body["input"][0];
    if first["role"] == "developer" || first["role"] == "system" {
        if let Some(text) = first["content"][0]["text"].as_str() {
            return text.to_owned();
        }
    }
    String::new()
}

/// With_instructions moves an OpenAI request's developer message back to `instructions`, so what
/// tests read of a request's input is what the user and the model said.
pub fn with_instructions(mut body: Value) -> Value {
    if body["instructions"].is_string() {
        return body;
    }
    let text = instructions_of(&body);
    if let Some(input) = body["input"].as_array_mut() {
        if input
            .first()
            .is_some_and(|first| first["role"] == "developer" || first["role"] == "system")
        {
            input.remove(0);
            body["instructions"] = Value::String(text);
        }
    }
    body
}

/// A covalent that runs. It ends when this is dropped, and its folder goes with it.
pub struct Covalent {
    pub model: Arc<Model>,
    pub url: String,
    pub token: String,
    home: tempfile::TempDir,
    env: Vec<(String, String)>,
    child: Option<Child>,
}

impl Covalent {
    /// Starts covalent; the model gives these replies in this order.
    pub fn start(replies: Vec<Reply>) -> Covalent {
        Covalent::with_env(replies, &[])
    }

    /// The same with more environment variables, which win over the fixture's own.
    pub fn with_env(replies: Vec<Reply>, more: &[(&str, &str)]) -> Covalent {
        let model = Arc::new(Model::default());
        replies.into_iter().for_each(|reply| model.push(reply));
        // Under /tmp, because coding sessions listen on sockets there, whose paths must be short.
        let home = tempfile::tempdir_in("/tmp").unwrap();
        let path = |name: &str| home.path().join(name).display().to_string();
        std::fs::create_dir_all(path("web")).unwrap();
        std::fs::write(home.path().join("web/index.html"), "<!doctype html>").unwrap();
        let mut env: Vec<(String, String)> = [
            ("PATH", std::env::var("PATH").unwrap_or_default()),
            ("HOME", path("")),
            ("XDG_CONFIG_HOME", path("config")),
            ("XDG_CACHE_HOME", path("cache")),
            ("GIT_CONFIG_GLOBAL", path("gitconfig")),
            ("COVALENT_DATA_DIR", path("data")),
            ("COVALENT_WEB_DIR", path("web")),
            ("COVALENT_MODEL", "gpt-6-luna".into()),
            ("COVALENT_TITLE_MODEL", "gpt-6-luna".into()),
            ("OPENAI_API_KEY", "a-key-of-the-tests".into()),
            ("REAGENT_OPENAI_AUTH", "key".into()),
            ("REAGENT_OPENAI_BASE_URL", model.clone().serve()),
            ("NO_PROXY", "127.0.0.1".into()),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
        for (name, value) in more {
            env.retain(|(have, _)| have != name);
            env.push((name.to_string(), value.to_string()));
        }
        let mut app = Covalent {
            model,
            url: String::new(),
            token: String::new(),
            home,
            env,
            child: None,
        };
        app.run();
        app
    }

    fn run(&mut self) {
        // Another process may take the port between finding it and using it.
        for _ in 0..5 {
            let free = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = free.local_addr().unwrap().port();
            drop(free);
            let log = std::fs::File::create(self.home.path().join("log")).unwrap();
            let mut child = self
                .command(&[])
                .env("COVALENT_PORT", port.to_string())
                .stdin(Stdio::null())
                .stdout(log.try_clone().unwrap())
                .stderr(log)
                .spawn()
                .unwrap();
            let end = Instant::now() + Duration::from_secs(30);
            while child.try_wait().unwrap().is_none() {
                if self.log().contains("covalent: serving ") {
                    self.child = Some(child);
                    self.url = format!("http://127.0.0.1:{port}");
                    let token = std::fs::read_to_string(self.data().join("token")).unwrap();
                    self.token = token.trim().to_owned();
                    return;
                }
                assert!(Instant::now() < end, "covalent did not start");
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        panic!("covalent ended at its start: {}", self.log());
    }

    /// The program with these arguments in the fixture's environment, for its other commands.
    pub fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_covalent"));
        command.args(args).env_clear();
        command.envs(self.env.iter().map(|(name, value)| (name, value)));
        command.current_dir(self.home.path());
        command
    }

    /// Kills covalent, as a crash would, and starts it again on the same data folder.
    pub fn restart(&mut self) {
        self.stop();
        self.run();
    }

    pub fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub fn home(&self) -> &Path {
        self.home.path()
    }

    pub fn data(&self) -> PathBuf {
        self.home.path().join("data")
    }

    /// What covalent has printed since its last start.
    pub fn log(&self) -> String {
        std::fs::read_to_string(self.home.path().join("log")).unwrap_or_default()
    }

    /// A signed-in request, for what `api` does not cover: other headers, bodies or answers.
    pub fn request(&self, method: &str, path: &str) -> reqwest::blocking::RequestBuilder {
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(60))
            .build()
            .unwrap();
        let method = method.parse().unwrap();
        let url = format!("{}{path}", self.url);
        client.request(method, url).bearer_auth(&self.token)
    }

    /// One API call with a JSON body (`Value::Null` for none): the status and the JSON answer.
    pub fn api(&self, method: &str, path: &str, body: Value) -> (u16, Value) {
        let mut request = self.request(method, path);
        if !body.is_null() {
            request = request.json(&body);
        }
        let response = request.send().unwrap();
        let status = response.status().as_u16();
        (status, response.json().unwrap_or(Value::Null))
    }

    /// A new chat's id.
    pub fn chat(&self) -> String {
        let (status, body) = self.api("POST", "/api/chats", json!({}));
        assert_eq!(status, 200, "{body}");
        body["chat"]["id"].as_str().unwrap().to_owned()
    }

    /// Puts a file into the chat's folder and returns the name it got.
    pub fn upload(&self, chat: &str, name: &str, bytes: &[u8]) -> String {
        let request = self.request("PUT", &format!("/api/chats/{chat}/files/{name}"));
        let response = request.body(bytes.to_vec()).send().unwrap();
        assert_eq!(response.status().as_u16(), 200);
        let saved: Value = response.json().unwrap();
        saved["path"].as_str().unwrap().to_owned()
    }

    /// Sends a message and returns at once.
    pub fn send(&self, chat: &str, text: &str) {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let body = json!({"request_id": format!("request-{n}"), "text": text});
        let (status, body) = self.api("POST", &format!("/api/chats/{chat}/messages"), body);
        assert_eq!(status, 200, "{body}");
    }

    /// Sends a message, waits for the reply and returns the chat as the API gives it.
    pub fn say(&self, chat: &str, text: &str) -> Value {
        self.send(chat, text);
        self.settled(chat)
    }

    /// The chat once no message of it is pending.
    pub fn settled(&self, chat: &str) -> Value {
        self.until(chat, |body| {
            let messages = body["messages"].as_array().unwrap();
            !messages.iter().any(|m| m["status"] == "pending")
        })
    }

    /// The chat once `done` holds for it.
    pub fn until(&self, chat: &str, done: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let (status, body) = self.api("GET", &format!("/api/chats/{chat}"), Value::Null);
            assert_eq!(status, 200, "{body}");
            if done(&body) {
                return body;
            }
            assert!(Instant::now() < end, "the chat never got there: {body}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Covalent {
    fn drop(&mut self) {
        self.stop();
        // Coding sessions are processes of their own that outlive covalent. Theirs is the only
        // environment that names this folder.
        let home = format!("{}/", self.home.path().display());
        let listed = Command::new("ps")
            .args(["eww", "-A", "-o", "pid=,command="])
            .output();
        for line in String::from_utf8_lossy(&listed.map(|o| o.stdout).unwrap_or_default()).lines() {
            if let Some(pid) = line
                .split_whitespace()
                .next()
                .filter(|_| line.contains(&home))
            {
                let _ = Command::new("kill").args(["-9", pid]).status();
            }
        }
    }
}
