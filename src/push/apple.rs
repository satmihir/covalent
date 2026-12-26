//! Notifications to the iPhone app, sent straight to Apple's push service. It speaks only HTTP/2,
//! so it has a connection of its own here and the clients that stream model replies stay as they are.
use super::{send::Outcome, Answer};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine as _,
};
use ring::{rand::SystemRandom, signature};
use serde_json::{json, Value};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::io::{AsyncRead, AsyncWrite};

/// An app run from Xcode has a token for the first, one from TestFlight or the App Store for the
/// second. Which one a token is for cannot be read from it.
const HOSTS: [&str; 2] = [
    "https://api.sandbox.push.apple.com",
    "https://api.push.apple.com",
];
/// Apple wants a provider token less than an hour old and not renewed within twenty minutes.
const TOKEN_LASTS: u64 = 40 * 60;

/// Phone is one installed copy of the app: its device token and its bundle identifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Phone {
    pub token: String,
    pub app: String,
}
impl Phone {
    pub fn validate(&self) -> Result<(), String> {
        let hex = self.token.bytes().all(|c| c.is_ascii_hexdigit());
        if !hex || !(64..=200).contains(&self.token.len()) {
            return Err("Invalid device token.".into());
        }
        let named = |c: u8| c.is_ascii_alphanumeric() || c == b'.' || c == b'-';
        if self.app.is_empty() || self.app.len() > 155 || !self.app.bytes().all(named) {
            return Err("Invalid app identifier.".into());
        }
        Ok(())
    }
}

/// Apple is the owner's push key, made in their Apple Developer account.
pub struct Apple {
    key: signature::EcdsaKeyPair,
    key_id: String,
    team: String,
    hosts: [String; 2],
    token: Mutex<Option<(u64, String)>>,
}
impl Apple {
    /// From_env reads the key that COVALENT_APNS_KEY names, if any. Its file keeps the name Apple
    /// gives it, AuthKey_<key ID>.p8.
    pub fn from_env() -> Result<Option<Apple>, String> {
        let set = |name| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let Some(path) = set("COVALENT_APNS_KEY") else {
            return Ok(None);
        };
        let team = set("COVALENT_APNS_TEAM").ok_or("COVALENT_APNS_TEAM is not set.")?;
        let path = Path::new(path.trim());
        let key_id = path
            .file_stem()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix("AuthKey_"))
            .ok_or("The file COVALENT_APNS_KEY names must be called AuthKey_<key ID>.p8.")?;
        let pem = std::fs::read_to_string(path)
            .map_err(|e| format!("Could not read the file COVALENT_APNS_KEY names: {e}"))?;
        let hosts = match set("COVALENT_APNS_HOST") {
            Some(host) => {
                let host = host.trim().trim_end_matches('/').to_string();
                let url = reqwest::Url::parse(&host).ok();
                url.filter(|url| matches!(url.scheme(), "http" | "https") && url.path() == "/")
                    .ok_or(
                        "COVALENT_APNS_HOST must be an address such as http://127.0.0.1:8080.",
                    )?;
                [host.clone(), host]
            }
            None => HOSTS.map(String::from),
        };
        Apple::new(&pem, key_id, team.trim(), hosts).map(Some)
    }
    /// Elsewhere is the address that takes the place of Apple's own, if one does.
    pub fn elsewhere(&self) -> Option<&str> {
        let [first, second] = &self.hosts;
        (first == second).then_some(first)
    }
    pub fn new(pem: &str, key_id: &str, team: &str, hosts: [String; 2]) -> Result<Apple, String> {
        let invalid = "The file COVALENT_APNS_KEY names is not an Apple push key.";
        let base64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
        let der = STANDARD.decode(base64.trim()).map_err(|_| invalid)?;
        let key = signature::EcdsaKeyPair::from_pkcs8(
            &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
            &der,
            &SystemRandom::new(),
        )
        .map_err(|_| invalid)?;
        Ok(Apple {
            key,
            key_id: key_id.into(),
            team: team.into(),
            hosts,
            token: Mutex::new(None),
        })
    }
    fn authorization(&self) -> Result<String, String> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "Invalid system clock.")?
            .as_secs();
        let mut kept = self.token.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((made, token)) = kept.as_ref() {
            if now >= *made && now - made < TOKEN_LASTS {
                return Ok(token.clone());
            }
        }
        let part = |value: Value| URL_SAFE_NO_PAD.encode(value.to_string());
        let header = part(json!({"alg":"ES256","kid":self.key_id}));
        let claims = part(json!({"iss":self.team,"iat":now}));
        let data = format!("{header}.{claims}");
        let sig = self
            .key
            .sign(&SystemRandom::new(), data.as_bytes())
            .map_err(|_| "Could not sign Apple push token.")?;
        let token = format!("bearer {data}.{}", URL_SAFE_NO_PAD.encode(sig.as_ref()));
        *kept = Some((now, token.clone()));
        Ok(token)
    }

    /// Deliver sends one notification and waits for Apple's answer. It blocks, so it is called
    /// on a thread of its own.
    pub(super) fn deliver(&self, phone: &Phone, topic: &str, payload: &[u8]) -> Answer {
        let (mut host, mut gone) = (&self.hosts[0], String::new());
        let sent = self.ask(phone, topic, payload, &mut host, &mut gone);
        Answer::new(host, sent, &gone)
    }
    /// Ask tells in `asked` which host answered last and in `gone` its word for a token that is
    /// no phone's any more.
    fn ask<'a>(
        &'a self,
        phone: &Phone,
        topic: &str,
        payload: &[u8],
        asked: &mut &'a String,
        gone: &mut String,
    ) -> Result<Outcome, String> {
        let body = alert(payload, topic)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("Could not start push delivery: {e}"))?;
        let hosts = if self.elsewhere().is_some() { 1 } else { 2 };
        for host in &self.hosts[..hosts] {
            *asked = host;
            let sent = self.post(host, phone, topic, body.clone());
            let (status, reason) = runtime
                .block_on(async { tokio::time::timeout(Duration::from_secs(15), sent).await })
                .map_err(|_| "Apple's push service did not answer.")??;
            *gone = format!("{status} {reason}");
            match (status, reason.as_str()) {
                (200, _) => return Ok(Outcome::Delivered),
                // The token may be the other host's.
                (400, "BadDeviceToken") => continue,
                (410, _) => return Ok(Outcome::Gone),
                _ => {
                    return Ok(Outcome::Failed(format!(
                        "Apple's push service returned {status} {reason}."
                    )))
                }
            }
        }
        Ok(Outcome::Gone)
    }
    async fn post(
        &self,
        host: &str,
        phone: &Phone,
        topic: &str,
        body: Vec<u8>,
    ) -> Result<(u16, String), String> {
        let request = http::Request::post(format!("{host}/3/device/{}", phone.token))
            .header("authorization", self.authorization()?)
            .header("apns-topic", &phone.app)
            .header("apns-push-type", "alert")
            .header("apns-priority", "10")
            .header(
                "apns-expiration",
                (super::now_ms() / 1000 + 86400).to_string(),
            )
            // A newer notification about a job takes the place of its last one.
            .header("apns-collapse-id", topic)
            .body(())
            .map_err(|e| e.to_string())?;
        let unreached = |e: std::io::Error| format!("Could not reach Apple's push service: {e}");
        let url = reqwest::Url::parse(host).map_err(|_| "Invalid push host.")?;
        let name = url.host_str().ok_or("Invalid push host.")?.to_string();
        let port = url.port_or_known_default().unwrap_or(443);
        let socket = tokio::net::TcpStream::connect(format!("{name}:{port}"))
            .await
            .map_err(unreached)?;
        if url.scheme() == "http" {
            return exchange(socket, request, body).await;
        }
        let roots = tokio_rustls::rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
        let mut config = tokio_rustls::rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![b"h2".to_vec()];
        let name = name.try_into().map_err(|_| "Invalid push host.")?;
        let socket = tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(name, socket)
            .await
            .map_err(unreached)?;
        exchange(socket, request, body).await
    }
}

/// Exchange makes one request over HTTP/2: the answer's status, and Apple's reason if it refused.
async fn exchange<S>(
    socket: S,
    request: http::Request<()>,
    body: Vec<u8>,
) -> Result<(u16, String), String>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let failed = |e: h2::Error| format!("Could not deliver to Apple's push service: {e}");
    let (client, connection) = h2::client::handshake(socket).await.map_err(failed)?;
    tokio::spawn(connection);
    let mut client = client.ready().await.map_err(failed)?;
    let (response, mut stream) = client.send_request(request, false).map_err(failed)?;
    stream.send_data(body.into(), true).map_err(failed)?;
    let response = response.await.map_err(failed)?;
    let status = response.status().as_u16();
    let mut incoming = response.into_body();
    let mut bytes = Vec::new();
    while let Some(chunk) = incoming.data().await {
        let chunk = chunk.map_err(failed)?;
        let _ = incoming.flow_control().release_capacity(chunk.len());
        bytes.extend_from_slice(&chunk);
        if bytes.len() > 4096 {
            break;
        }
    }
    let reason = serde_json::from_slice::<Value>(&bytes).unwrap_or_default();
    Ok((status, reason["reason"].as_str().unwrap_or("").to_string()))
}

/// Alert is a notification's payload in Apple's form. The app opens its url when it is tapped.
fn alert(payload: &[u8], topic: &str) -> Result<Vec<u8>, String> {
    let from: Value = serde_json::from_slice(payload).map_err(|e| e.to_string())?;
    let body = json!({
        "aps": {
            "alert": {"title": from["title"], "body": from["body"]},
            "sound": "default",
            "thread-id": topic,
        },
        "url": from["url"],
    });
    Ok(body.to_string().into_bytes())
}
