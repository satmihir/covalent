use crate::access::fresh;
use crate::chats::Failure;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use reagent::session_api::{McpHostServer, McpTokenSource};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

/// Service is one of Google's own MCP servers, offered read only: its scope lets the token do
/// nothing else, and `tools` are the only ones a chat can find or call.
struct Service {
    alias: &'static str,
    label: &'static str,
    url: &'static str,
    scope: &'static str,
    /// description tells the model what the server is for.
    description: &'static str,
    tools: &'static [&'static str],
    /// strangers marks messages anyone can write into, which could talk a chat into leaking
    /// what it reads. Such a service is off in every chat until the user turns it on.
    strangers: bool,
}

/// SERVICES lists what can be connected. Tools and scopes were read from Google's servers on
/// 2026-12-23; no tool that writes accepts any of these scopes. Google Chat is left out because
/// it needs a Workspace account.
const SERVICES: &[Service] = &[
    Service {
        alias: "google-gmail",
        label: "Gmail",
        url: "https://gmailmcp.googleapis.com/mcp/v1",
        scope: "https://www.googleapis.com/auth/gmail.readonly",
        description: "The user's Gmail, read only: search and read their mail, drafts and labels",
        tools: &[
            "search_threads",
            "get_thread",
            "get_message",
            "list_labels",
            "list_drafts",
            "get_draft",
            "list_filters",
        ],
        strangers: true,
    },
    Service {
        alias: "google-calendar",
        label: "Calendar",
        url: "https://calendarmcp.googleapis.com/mcp/v1",
        scope: "https://www.googleapis.com/auth/calendar.readonly",
        description: "The user's Google Calendar, read only: their events, calendars and free time",
        tools: &[
            "list_events",
            "get_event",
            "search_events",
            "list_calendars",
            "suggest_time",
        ],
        strangers: false,
    },
    Service {
        alias: "google-drive",
        label: "Drive",
        url: "https://drivemcp.googleapis.com/mcp/v1",
        scope: "https://www.googleapis.com/auth/drive.readonly",
        description: "The user's Google Drive, read only: find files and read what they say",
        // Not download_file_content, whose encoded bytes no reply could hold.
        tools: &[
            "search_files",
            "read_file_content",
            "list_recent_files",
            "get_file_metadata",
            "get_file_permissions",
            "list_file_revisions",
            "list_shared_drives",
            "get_shared_drive_metadata",
        ],
        strangers: false,
    },
    Service {
        alias: "google-docs",
        label: "Docs",
        url: "https://docsmcp.googleapis.com/mcp/v1",
        scope: "https://www.googleapis.com/auth/documents.readonly",
        description: "The user's Google Docs, read only: read a document by its ID or link",
        tools: &["read_doc"],
        strangers: false,
    },
    Service {
        alias: "google-sheets",
        label: "Sheets",
        url: "https://sheetsmcp.googleapis.com/mcp/v1",
        scope: "https://www.googleapis.com/auth/spreadsheets.readonly",
        description: "The user's Google Sheets, read only: read a spreadsheet by its ID or link",
        tools: &["get_spreadsheet", "get_values"],
        strangers: false,
    },
    Service {
        alias: "google-slides",
        label: "Slides",
        url: "https://slidesmcp.googleapis.com/mcp/v1",
        scope: "https://www.googleapis.com/auth/presentations.readonly",
        description: "The user's Google Slides, read only: read a presentation by its ID or link",
        // Not read_slide_page_thumbnail, which answers with a link no chat can open.
        tools: &["read_presentation", "read_slide_page"],
        strangers: false,
    },
    Service {
        alias: "google-tasks",
        label: "Tasks",
        url: "https://tasksmcp.googleapis.com/mcp/v1",
        scope: "https://www.googleapis.com/auth/tasks.readonly",
        description: "The user's Google Tasks, read only: their task lists and tasks",
        tools: &["list_task_lists", "list_tasks", "get_task"],
        strangers: false,
    },
];

/// CALLBACK is the path Google sends the browser back to.
pub const CALLBACK: &str = "/api/connections/google/callback";

/// SIGN_IN is how long a sign-in may take from leaving for Google to coming back.
const SIGN_IN: Duration = Duration::from_secs(600);

/// SPARE is the life an access token must have left to be used again.
const SPARE: Duration = Duration::from_secs(300);

/// ANSWER bounds each request to Google, inside the 15 seconds re:agent waits for a token.
const ANSWER: Duration = Duration::from_secs(10);

const EXPIRED: &str =
    "The Google sign-in has expired. The user can reconnect Google under Connections in Covalent's sidebar.";
const NOT_CONNECTED: &str =
    "This Google service is no longer connected. The user can connect it under Connections in Covalent's sidebar.";

/// Client is the OAuth client the owner registered with Google. It has no Debug, so its secret
/// cannot be logged by accident.
pub struct Client {
    pub id: String,
    pub secret: String,
}

struct Endpoints {
    authorize: String,
    token: String,
    revoke: String,
}

/// Grant is the sign-in kept in the data folder, readable only by its owner.
#[derive(Clone, Serialize, Deserialize)]
pub struct Grant {
    refresh_token: String,
    email: Option<String>,
    /// services holds the aliases the user picked and Google granted.
    services: Vec<String>,
    /// expired means Google refused the refresh token, so only a new sign-in helps.
    #[serde(default)]
    expired: bool,
}

/// Access is a short-lived token, kept only in memory.
struct Access {
    token: String,
    until: SystemTime,
}

/// Start is a sign-in that left for Google and has not come back.
struct Start {
    state: String,
    verifier: String,
    redirect: String,
    services: Vec<String>,
    until: SystemTime,
}

/// Signed is a finished sign-in that no chat can use yet.
pub struct Signed {
    grant: Grant,
    access: Access,
}

/// Google signs in to the user's Google account and gives chats its MCP servers.
pub struct Google {
    client: Client,
    endpoints: Endpoints,
    path: PathBuf,
    /// refreshing lets one token request run at a time. Lock it before `held`.
    refreshing: Mutex<()>,
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    grant: Option<Grant>,
    access: Option<Access>,
    starts: Vec<Start>,
}

impl std::fmt::Debug for Google {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Google")
    }
}

impl Google {
    /// Open reads the sign-in kept in `data`, if there is one.
    pub fn open(data: &Path, client: Client) -> Result<Arc<Self>, String> {
        let endpoints = Endpoints {
            authorize: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            revoke: "https://oauth2.googleapis.com/revoke".into(),
        };
        Self::open_at(data, client, endpoints)
    }

    fn open_at(data: &Path, client: Client, endpoints: Endpoints) -> Result<Arc<Self>, String> {
        let path = data.join("google.json");
        let grant = match std::fs::read(&path) {
            Ok(bytes) => Some(serde_json::from_slice(&bytes).map_err(|_| {
                format!(
                    "{} is not a saved Google sign-in; delete it and connect again",
                    path.display()
                )
            })?),
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(format!("read {}: {error}", path.display())),
        };
        Ok(Arc::new(Self {
            client,
            endpoints,
            path,
            refreshing: Mutex::default(),
            held: Mutex::new(Held {
                grant,
                ..Held::default()
            }),
        }))
    }

    fn connected(&self) -> impl Iterator<Item = &'static Service> {
        let services = self
            .held
            .lock()
            .unwrap()
            .grant
            .as_ref()
            .map(|g| g.services.clone());
        let services = services.unwrap_or_default();
        SERVICES
            .iter()
            .filter(move |s| services.iter().any(|alias| alias == s.alias))
    }

    /// Aliases names the connected servers.
    pub fn aliases(&self) -> Vec<String> {
        self.connected().map(|s| s.alias.to_owned()).collect()
    }

    /// Opt_in names the connected servers a chat has only once the user turns them on.
    pub fn opt_in(&self) -> Vec<String> {
        self.connected()
            .filter(|s| s.strangers)
            .map(|s| s.alias.to_owned())
            .collect()
    }

    /// Servers describes the connected servers among `aliases` to re:agent.
    pub fn servers(self: &Arc<Self>, aliases: &[String]) -> Vec<McpHostServer> {
        self.connected()
            .filter(|s| aliases.iter().any(|alias| alias == s.alias))
            .map(|s| {
                let tools: Vec<String> = s.tools.iter().map(|t| (*t).to_owned()).collect();
                let google = self.clone();
                McpHostServer {
                    alias: s.alias.into(),
                    url: s.url.into(),
                    description: Some(s.description.into()),
                    tools: Some(tools.clone()),
                    read_only_tools: tools,
                    token: Some(McpTokenSource::new(move |rejected| {
                        google.token(s.alias, rejected)
                    })),
                }
            })
            .collect()
    }

    /// Token returns an access token for a connected service, refreshing it when it is about
    /// to expire or is the one Google just `rejected`. An error is meant for the model.
    fn token(&self, alias: &str, rejected: Option<&str>) -> Result<String, String> {
        let _one = self.refreshing.lock().unwrap();
        let refresh_token = {
            let held = self.held.lock().unwrap();
            let grant = held
                .grant
                .as_ref()
                .filter(|g| g.services.iter().any(|s| s == alias))
                .ok_or(NOT_CONNECTED)?;
            if grant.expired {
                return Err(EXPIRED.into());
            }
            if let Some(access) = &held.access {
                if rejected != Some(&access.token) && access.until > SystemTime::now() + SPARE {
                    return Ok(access.token.clone());
                }
            }
            grant.refresh_token.clone()
        };
        let answer = self.post(
            &self.endpoints.token,
            &[
                ("grant_type", "refresh_token"),
                ("refresh_token", &refresh_token),
                ("client_id", &self.client.id),
                ("client_secret", &self.client.secret),
            ],
        );
        let mut held = self.held.lock().unwrap();
        // The user may have disconnected, or signed in again, while Google was answering.
        let Some(grant) = held
            .grant
            .as_mut()
            .filter(|g| g.refresh_token == refresh_token)
        else {
            return Err(NOT_CONNECTED.into());
        };
        match answer.and_then(|answer| Access::from(&answer)) {
            Ok(access) => {
                let token = access.token.clone();
                held.access = Some(access);
                Ok(token)
            }
            Err(error) if error == "invalid_grant" => {
                grant.expired = true;
                if let Err(error) = save(&self.path, grant) {
                    eprintln!("covalent: {error}");
                }
                held.access = None;
                Err(EXPIRED.into())
            }
            Err(error) => Err(format!(
                "Google did not renew the sign-in ({error}). Trying again later may work."
            )),
        }
    }

    /// Begin starts a sign-in for `services` and returns the Google page to send the user to.
    pub fn begin(&self, services: Vec<String>, redirect: String) -> Result<String, Failure> {
        let picked: Vec<_> = SERVICES
            .iter()
            .filter(|s| services.iter().any(|alias| alias == s.alias))
            .collect();
        if picked.is_empty() || picked.len() != services.len() {
            return Err(Failure::new(
                400,
                "invalid_argument",
                "Pick at least one Google service.",
            ));
        }
        let random = || fresh().map_err(|e| Failure::new(500, "internal", e));
        let (state, verifier) = (random()?, random()?);
        // openid and email name the account, so the user can see which one is connected.
        let scope = std::iter::once("openid email")
            .chain(picked.iter().map(|s| s.scope))
            .collect::<Vec<_>>()
            .join(" ");
        let url = reqwest::Url::parse_with_params(
            &self.endpoints.authorize,
            &[
                ("client_id", self.client.id.as_str()),
                ("redirect_uri", &redirect),
                ("response_type", "code"),
                ("scope", &scope),
                ("state", &state),
                (
                    "code_challenge",
                    &URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier)),
                ),
                ("code_challenge_method", "S256"),
                // Together these make Google return a refresh token every time.
                ("access_type", "offline"),
                ("prompt", "consent"),
            ],
        )
        .map_err(|e| Failure::new(500, "internal", e.to_string()))?;
        let now = SystemTime::now();
        let mut held = self.held.lock().unwrap();
        held.starts.retain(|s| s.until > now);
        held.starts.push(Start {
            state,
            verifier,
            redirect,
            services,
            until: now + SIGN_IN,
        });
        Ok(url.into())
    }

    /// Finish trades the code Google sent back for a sign-in. `state` is random, single use and
    /// known only to the browser that began, so it is what authorizes the callback. An error is
    /// meant for the user.
    pub fn finish(&self, state: &str, code: &str) -> Result<Signed, String> {
        let start = {
            let mut held = self.held.lock().unwrap();
            let now = SystemTime::now();
            held.starts.retain(|s| s.until > now);
            let index = held.starts.iter().position(|s| s.state == state);
            held.starts.swap_remove(index.ok_or(
                "This sign-in has expired or was already used. Start again from Connections.",
            )?)
        };
        let answer = self
            .post(
                &self.endpoints.token,
                &[
                    ("grant_type", "authorization_code"),
                    ("code", code),
                    ("code_verifier", &start.verifier),
                    ("redirect_uri", &start.redirect),
                    ("client_id", &self.client.id),
                    ("client_secret", &self.client.secret),
                ],
            )
            .map_err(|e| format!("Google did not complete the sign-in ({e})."))?;
        let access = Access::from(&answer)
            .map_err(|e| format!("Google did not complete the sign-in ({e})."))?;
        let refresh_token = answer["refresh_token"]
            .as_str()
            .ok_or("Google did not allow Covalent to stay signed in. Try connecting again.")?;
        // The user can untick any of what was asked for on Google's page.
        let granted: Vec<_> = answer["scope"].as_str().unwrap_or("").split(' ').collect();
        let services: Vec<String> = SERVICES
            .iter()
            .filter(|s| start.services.iter().any(|alias| alias == s.alias))
            .filter(|s| {
                s.scope
                    .split_whitespace()
                    .all(|scope| granted.contains(&scope))
            })
            .map(|s| s.alias.to_owned())
            .collect();
        if services.is_empty() {
            return Err(
                "None of the access was allowed on Google's page, so nothing is connected.".into(),
            );
        }
        Ok(Signed {
            grant: Grant {
                refresh_token: refresh_token.into(),
                email: answer["id_token"].as_str().and_then(email),
                services,
                expired: false,
            },
            access,
        })
    }

    /// Adopt keeps a finished sign-in and puts its servers in reach of chats. First, `guard` is
    /// given the new servers a chat must not have until the user turns them on.
    pub fn adopt(
        &self,
        signed: Signed,
        guard: impl FnOnce(Vec<String>) -> Result<(), Failure>,
    ) -> Result<(), Failure> {
        let _one = self.refreshing.lock().unwrap();
        let before = self.aliases();
        guard(
            SERVICES
                .iter()
                .filter(|s| s.strangers)
                .map(|s| s.alias.to_owned())
                .filter(|alias| signed.grant.services.contains(alias) && !before.contains(alias))
                .collect(),
        )?;
        save(&self.path, &signed.grant).map_err(|e| Failure::new(500, "internal", e))?;
        let mut held = self.held.lock().unwrap();
        held.grant = Some(signed.grant);
        held.access = Some(signed.access);
        Ok(())
    }

    /// Disconnect forgets the sign-in, then asks Google to revoke it and reports whether it did.
    pub fn disconnect(&self) -> Result<bool, Failure> {
        let grant = {
            let mut held = self.held.lock().unwrap();
            match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() != ErrorKind::NotFound => {
                    return Err(Failure::new(
                        500,
                        "internal",
                        format!("remove {}: {e}", self.path.display()),
                    ))
                }
                _ => {}
            }
            held.access = None;
            held.starts.clear();
            held.grant.take()
        };
        // Google has already ended an expired one.
        Ok(grant.is_none_or(|g| {
            g.expired
                || self
                    .post(&self.endpoints.revoke, &[("token", &g.refresh_token)])
                    .is_ok()
        }))
    }

    /// Post sends a form to Google and returns its JSON answer. An error is a short reason
    /// that never holds what was sent.
    fn post(&self, url: &str, form: &[(&str, &str)]) -> Result<Value, String> {
        // Built for each request, which is about one an hour.
        let response = reqwest::blocking::Client::builder()
            .timeout(ANSWER)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .and_then(|client| client.post(url).form(form).send())
            .map_err(|e| {
                if e.is_timeout() {
                    "it took too long to answer"
                } else {
                    "it could not be reached"
                }
            })?;
        let status = response.status();
        let body: Value = response.json().unwrap_or_default();
        if status.is_success() {
            return Ok(body);
        }
        Err(body["error"]
            .as_str()
            .and_then(code)
            .unwrap_or_else(|| format!("HTTP {}", status.as_u16())))
    }
}

/// Status describes the connection for the Connections screen, without any credential.
/// `redirect` is the address to register with Google.
pub fn status(google: Option<&Arc<Google>>, redirect: &str) -> Value {
    let grant = google.and_then(|g| g.held.lock().unwrap().grant.clone());
    let services: Vec<_> = SERVICES
        .iter()
        .map(|s| {
            json!({
                "alias": s.alias,
                "label": s.label,
                "connected": grant.as_ref().is_some_and(|g| g.services.iter().any(|a| a == s.alias)),
                "opt_in": s.strangers,
            })
        })
        .collect();
    json!({
        "configured": google.is_some(),
        "state": match &grant {
            None => "disconnected",
            Some(grant) if grant.expired => "expired",
            Some(_) => "connected",
        },
        "email": grant.and_then(|g| g.email),
        "services": services,
        "redirect": redirect,
    })
}

impl Access {
    fn from(answer: &Value) -> Result<Self, String> {
        let token = answer["access_token"]
            .as_str()
            .filter(|t| !t.is_empty())
            .ok_or("its answer held no token")?;
        let life = Duration::from_secs(answer["expires_in"].as_u64().unwrap_or(3600).min(86400));
        Ok(Self {
            token: token.into(),
            until: SystemTime::now() + life,
        })
    }
}

/// Code returns an OAuth error code if it is only that, so nothing else is shown.
pub fn code(text: &str) -> Option<String> {
    let plain = |b: u8| b.is_ascii_lowercase() || b == b'_';
    (!text.is_empty() && text.len() <= 40 && text.bytes().all(plain)).then(|| text.to_owned())
}

/// Email reads the address in an ID token. It came straight from Google over TLS, so its
/// signature need not be checked, and it is only shown.
fn email(id_token: &str) -> Option<String> {
    let payload = URL_SAFE_NO_PAD.decode(id_token.split('.').nth(1)?).ok()?;
    let claims: Value = serde_json::from_slice(&payload).ok()?;
    Some(claims["email"].as_str()?.to_owned())
}

/// Save replaces the kept sign-in whole, so a crash leaves the old one or the new one.
fn save(path: &Path, grant: &Grant) -> Result<(), String> {
    let staged = path.with_extension("tmp");
    let _ = std::fs::remove_file(&staged);
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&staged)
        .and_then(|mut file: File| {
            file.write_all(&serde_json::to_vec(grant)?)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&staged, path))
        .map_err(|e| format!("save the Google sign-in in {}: {e}", path.display()))
}

#[cfg(test)]
#[path = "google_tests.rs"]
pub mod tests;
