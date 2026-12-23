mod access;
mod activity;
mod attach;
mod chats;
mod coding;
mod confirmation;
mod files;
mod google;
mod http;
#[cfg(test)]
mod mcp_chat_tests;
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
    // `covalent reagent ARGS` is re:agent's own command line, for signing in and inspecting.
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|arg| arg == "reagent") {
        reagent::terminal::install_panic_hook();
        std::process::exit(reagent::cli::main_os(args[1..].to_vec()));
    }
    // `covalent reactor-seat` serves one coding session, in a process of its own from this
    // same binary that outlives a restart of the server.
    if args.first().is_some_and(|arg| arg == "reactor-seat") {
        let args: Vec<String> = args[1..]
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        std::process::exit(reactor::seat::main(&args));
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

/// Parses the operator's selection without reading credentials or connecting to MCP.
fn mcp_servers(value: &str) -> Result<Vec<String>, &'static str> {
    let mut servers = Vec::new();
    if value.trim().is_empty() {
        return Ok(servers);
    }
    for alias in value.split(',').map(str::trim) {
        // Match re:agent's alias syntax before exposing names in the chat bootstrap.
        let mut bytes = alias.bytes();
        if alias.len() > 32
            || !bytes.next().is_some_and(|b| b.is_ascii_lowercase())
            || !bytes
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
        {
            return Err("COVALENT_MCP_SERVERS must be a comma-separated list of server aliases (1–32 characters, starting with a lowercase ASCII letter, then lowercase letters, digits, '-' or '_')");
        }
        if servers.iter().any(|name| name == alias) {
            return Err("COVALENT_MCP_SERVERS contains a duplicate server alias");
        }
        servers.push(alias.to_owned());
    }
    Ok(servers)
}

/// Google_client reads the OAuth client the owner registered with Google, which is both
/// variables or neither.
fn google_client(
    id: Option<String>,
    secret: Option<String>,
) -> Result<Option<google::Client>, &'static str> {
    match (id, secret) {
        (Some(id), Some(secret)) => Ok(Some(google::Client { id, secret })),
        (None, None) => Ok(None),
        _ => {
            Err("set both COVALENT_GOOGLE_CLIENT_ID and COVALENT_GOOGLE_CLIENT_SECRET, or neither")
        }
    }
}

async fn serve() -> Result<(), String> {
    let selection = match std::env::var("COVALENT_MCP_SERVERS") {
        Ok(value) => mcp_servers(&value)?,
        Err(std::env::VarError::NotPresent) => Vec::new(),
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err("COVALENT_MCP_SERVERS must be valid UTF-8".into());
        }
    };
    let data = data_dir()?;
    let token = access::Token::load(&data)?;
    let store =
        store::Store::open(&data.join("covalent.db")).map_err(|e| format!("open store: {e}"))?;
    let env = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
    let google = google_client(
        env("COVALENT_GOOGLE_CLIENT_ID"),
        env("COVALENT_GOOGLE_CLIENT_SECRET"),
    )?
    .map(|client| google::Google::open(&data, client))
    .transpose()?;
    let launch = chats::Launch {
        model: env("COVALENT_MODEL").or_else(default_model),
        effort: env("COVALENT_EFFORT"),
        title_model: env("COVALENT_TITLE_MODEL"),
        title_effort: env("COVALENT_TITLE_EFFORT"),
        scripted: None,
        data: data.clone(),
        mcp_servers: selection,
        google,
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
    let chats = chats::Chats::new(store, launch);
    // Coding sessions that went on without the server are followed again from here. Chats work
    // without them, so a failure is only said.
    if let Err(error) = chats.coding().reactor() {
        eprintln!("covalent: {error}");
    }
    let app = http::router(chats, voice, &web, &hosts, token);
    // No graceful shutdown: open event streams never finish, and re:agent has already saved
    // every accepted step, so Ctrl-C ending the process loses nothing a restart cannot report.
    axum::serve(listener, app)
        .await
        .map_err(|e| format!("serve: {e}"))
}

#[cfg(test)]
mod tests {
    use super::{google_client, mcp_servers};

    #[test]
    fn a_google_client_needs_both_its_id_and_its_secret() {
        let some = || Some("set".to_owned());
        assert!(google_client(None, None).unwrap().is_none());
        assert!(google_client(some(), some()).unwrap().is_some());
        assert!(google_client(some(), None).is_err());
        assert!(google_client(None, some()).is_err());
    }

    #[test]
    fn mcp_selection_is_opt_in_and_accepts_only_unique_aliases() {
        assert!(mcp_servers(" \t").unwrap().is_empty());
        assert_eq!(
            mcp_servers(" home, notes_2 , lan-3 ").unwrap(),
            ["home", "notes_2", "lan-3"]
        );
        for invalid in [
            "home,",
            ",home",
            "home,,notes",
            "Home",
            "0home",
            "https://host/mcp",
            "home, home",
        ] {
            let error = mcp_servers(invalid).unwrap_err();
            assert!(error.starts_with("COVALENT_MCP_SERVERS"));
            assert!(!error.contains(invalid), "{error}");
        }
        assert!(mcp_servers(&"a".repeat(32)).is_ok());
        assert!(mcp_servers(&"a".repeat(33)).is_err());
    }
}
