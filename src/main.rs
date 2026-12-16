mod access;
mod activity;
mod attach;
mod chats;
mod coding;
mod confirmation;
mod files;
mod http;
mod native_cli;
mod native_sessions;
mod native_transcript;
mod personalization;
mod repos;
mod speakable;
mod speech;
mod store;
mod title;
mod tools;
mod widget;
mod widget_voice;

use std::path::PathBuf;

fn main() {
    // `covalent reagent ARGS` is re:agent's own command line, so a coding Session runs in a
    // process of its own from this same binary and outlives a restart of the server.
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "reagent") {
        reagent::terminal::install_panic_hook();
        std::process::exit(reagent::cli::main_os(args[1..].to_vec()));
    }
    // `covalent token` prints the access token a new device signs in with.
    if args.first().is_some_and(|arg| arg == "token") {
        match data_dir().and_then(|data| access::Token::load(&data)) {
            Ok(token) => println!("{}", token.0),
            Err(error) => {
                eprintln!("covalent: {error}");
                std::process::exit(1);
            }
        }
        return;
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("start the async runtime");
    if let Err(error) = runtime.block_on(serve()) {
        eprintln!("covalent: {error}");
        std::process::exit(1);
    }
}

/// Default_model is GPT-6 Sol where its credentials are here: it starts answering seconds
/// sooner than 6.1 Sol, which voice mode feels most. Otherwise re:agent picks.
fn default_model() -> Option<String> {
    let mut config = serde_json::json!({ "model": "gpt-6-sol" });
    reagent::provider::configure(&mut config)
        .ok()
        .map(|_| "gpt-6-sol".to_owned())
}

/// Data_dir is where Covalent keeps its store, chat folders and access token.
fn data_dir() -> Result<PathBuf, String> {
    let data = match std::env::var_os("COVALENT_DATA_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?).join(".covalent"),
    };
    std::fs::create_dir_all(&data).map_err(|e| format!("create {}: {e}", data.display()))?;
    Ok(data)
}

async fn serve() -> Result<(), String> {
    let data = data_dir()?;
    let token = access::Token::load(&data)?;
    let store =
        store::Store::open(&data.join("covalent.db")).map_err(|e| format!("open store: {e}"))?;
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let launch = chats::Launch {
        model: env("COVALENT_MODEL").or_else(default_model),
        effort: env("COVALENT_EFFORT"),
        title_model: env("COVALENT_TITLE_MODEL"),
        title_effort: env("COVALENT_TITLE_EFFORT"),
        scripted: None,
        data: data.clone(),
        // Images are made with the OpenAI key, as voice is; without it chats make none.
        images: env("OPENAI_API_KEY").is_some(),
    };
    let web = env("COVALENT_WEB_DIR").map_or_else(|| PathBuf::from("web/dist"), PathBuf::from);
    let port = env("COVALENT_PORT").unwrap_or_else(|| "7420".into());
    // Loopback only: re:agent's Session API is trusted-local, with no authorization of its own.
    let address = format!("127.0.0.1:{port}");
    let listener = tokio::net::TcpListener::bind(&address)
        .await
        .map_err(|e| format!("listen on {address}: {e}"))?;
    println!("covalent: serving http://{address}");
    println!("covalent: a device signs in once with the access token `covalent token` prints");
    let voice = speech::Voice::from_env();
    if voice.is_none() {
        println!("covalent: voice is off; set OPENAI_API_KEY to turn it on");
    }
    // Extra names to answer to, such as the Tailscale name a phone reaches this Mac by.
    let hosts: Vec<String> = env("COVALENT_HOSTS")
        .map(|v| {
            v.split([',', ' '])
                .filter(|h| !h.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let app = http::router(chats::Chats::new(store, launch), voice, &web, &hosts, token);
    // No graceful shutdown: open event streams never finish, and re:agent has already saved
    // every accepted step, so Ctrl-C ending the process loses nothing a restart cannot report.
    axum::serve(listener, app)
        .await
        .map_err(|e| format!("serve: {e}"))
}
