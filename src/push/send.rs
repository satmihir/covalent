//! Web Push encryption and delivery. Network operations always run on their own thread.
use base64::{
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
    Engine as _,
};
use ring::{
    aead, agreement, hmac,
    rand::{SecureRandom, SystemRandom},
    signature::{self, KeyPair},
};
use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Keys {
    pub p256dh: String,
    pub auth: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Subscription {
    pub endpoint: String,
    pub keys: Keys,
}

fn decode(value: &str) -> Result<Vec<u8>, String> {
    URL_SAFE_NO_PAD
        .decode(value)
        .or_else(|_| URL_SAFE.decode(value))
        .map_err(|_| "Invalid base64url key.".into())
}
impl Subscription {
    pub fn validate(&self) -> Result<(), String> {
        let url = reqwest::Url::parse(&self.endpoint).map_err(|_| "Invalid push endpoint URL.")?;
        if !(url.scheme() == "https"
            || (url.scheme() == "http" && url.host_str() == Some("127.0.0.1")))
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err("Push endpoint must use HTTPS or localhost HTTP.".into());
        }
        let public = decode(&self.keys.p256dh)?;
        if public.len() != 65 || public[0] != 4 || decode(&self.keys.auth)?.len() != 16 {
            return Err("Invalid push subscription keys.".into());
        }
        Ok(())
    }
}

fn extract(salt: &[u8], ikm: &[u8]) -> Vec<u8> {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, salt), ikm)
        .as_ref()
        .to_vec()
}
fn expand(prk: &[u8], info: &[u8], len: usize) -> Vec<u8> {
    assert!(len <= 32);
    let mut input = info.to_vec();
    input.push(1);
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, prk), &input).as_ref()[..len].to_vec()
}
pub(super) fn derived(
    shared: &[u8],
    auth: &[u8],
    ua: &[u8],
    sender: &[u8],
    salt: &[u8],
) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let auth_prk = extract(auth, shared);
    let mut info = b"WebPush: info\0".to_vec();
    info.extend_from_slice(ua);
    info.extend_from_slice(sender);
    let ikm = expand(&auth_prk, &info, 32);
    let prk = extract(salt, &ikm);
    (
        ikm,
        expand(&prk, b"Content-Encoding: aes128gcm\0", 16),
        expand(&prk, b"Content-Encoding: nonce\0", 12),
    )
}
/// Seal a single RFC 8188 record, given the ECDH result and both public keys.
pub fn seal(
    shared: &[u8],
    auth: &[u8],
    ua: &[u8],
    sender: &[u8],
    salt: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, String> {
    if auth.len() != 16 || ua.len() != 65 || sender.len() != 65 || salt.len() != 16 {
        return Err("Invalid encryption parameters.".into());
    }
    let record_size = plaintext
        .len()
        .checked_add(17)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or("Push message is too large.")?
        .max(4096);
    let (_, cek, nonce) = derived(shared, auth, ua, sender, salt);
    let key = aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_128_GCM, &cek).map_err(|_| "Invalid encryption key.")?,
    );
    let nonce: [u8; 12] = nonce.try_into().map_err(|_| "Invalid nonce.")?;
    let mut encrypted = plaintext.to_vec();
    encrypted.push(2);
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::empty(),
        &mut encrypted,
    )
    .map_err(|_| "Could not encrypt push message.")?;
    let mut body = salt.to_vec();
    body.extend_from_slice(&record_size.to_be_bytes());
    body.push(65);
    body.extend_from_slice(sender);
    body.extend_from_slice(&encrypted);
    Ok(body)
}
fn encrypt(subscription: &Subscription, plaintext: &[u8]) -> Result<Vec<u8>, String> {
    subscription.validate()?;
    let ua = decode(&subscription.keys.p256dh)?;
    let auth = decode(&subscription.keys.auth)?;
    let rng = SystemRandom::new();
    let private = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng)
        .map_err(|_| "Could not generate push key.")?;
    let public = private
        .compute_public_key()
        .map_err(|_| "Could not compute push public key.")?;
    let mut salt = [0; 16];
    rng.fill(&mut salt)
        .map_err(|_| "Could not generate push salt.")?;
    let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, &ua);
    agreement::agree_ephemeral(private, &peer, |shared| {
        seal(shared, &auth, &ua, public.as_ref(), &salt, plaintext)
    })
    .map_err(|_| "Invalid push public key.")?
}
/// Generate the durable PKCS#8 VAPID identity.
pub fn generate_key() -> Result<Vec<u8>, String> {
    signature::EcdsaKeyPair::generate_pkcs8(
        &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
        &SystemRandom::new(),
    )
    .map(|v| v.as_ref().to_vec())
    .map_err(|_| "Could not generate VAPID key.".into())
}
pub fn public_key(pkcs8: &[u8]) -> Result<String, String> {
    let key = signature::EcdsaKeyPair::from_pkcs8(
        &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
        pkcs8,
        &SystemRandom::new(),
    )
    .map_err(|_| "Invalid VAPID key.")?;
    Ok(URL_SAFE_NO_PAD.encode(key.public_key().as_ref()))
}
fn authorization(endpoint: &str, pkcs8: &[u8]) -> Result<String, String> {
    let url = reqwest::Url::parse(endpoint).map_err(|_| "Invalid push endpoint.")?;
    let key = signature::EcdsaKeyPair::from_pkcs8(
        &signature::ECDSA_P256_SHA256_FIXED_SIGNING,
        pkcs8,
        &SystemRandom::new(),
    )
    .map_err(|_| "Invalid VAPID key.")?;
    let exp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "Invalid system clock.")?
        .as_secs()
        + 12 * 3600;
    let header = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"ES256"}"#);
    let claims = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&serde_json::json!({"aud":url.origin().ascii_serialization(),"exp":exp,"sub":"mailto:covalent@example.com"})).map_err(|_| "Could not encode VAPID claims.")?);
    let data = format!("{header}.{claims}");
    let sig = key
        .sign(&SystemRandom::new(), data.as_bytes())
        .map_err(|_| "Could not sign VAPID token.")?;
    Ok(format!(
        "vapid t={data}.{}, k={}",
        URL_SAFE_NO_PAD.encode(sig.as_ref()),
        URL_SAFE_NO_PAD.encode(key.public_key().as_ref())
    ))
}
#[derive(Debug)]
pub enum Outcome {
    Delivered,
    Gone,
    Failed(String),
}
impl Outcome {
    /// Of reads a browser's push service's answer.
    pub(super) fn of(status: reqwest::StatusCode) -> Outcome {
        if status.is_success() {
            Outcome::Delivered
        } else if status.as_u16() == 404 || status.as_u16() == 410 {
            Outcome::Gone
        } else {
            Outcome::Failed(format!("Push service returned {status}."))
        }
    }
}
/// Runs and drops the blocking client on a plain thread for the delivery test.
#[cfg(test)]
fn deliver(
    subscription: Subscription,
    pkcs8: Vec<u8>,
    topic: String,
    payload: Vec<u8>,
) -> std::thread::JoinHandle<Outcome> {
    std::thread::spawn(
        move || match deliver_inner(&subscription, &pkcs8, &topic, &payload) {
            Ok(outcome) => outcome,
            Err(e) => Outcome::Failed(e),
        },
    )
}
#[cfg(test)]
fn deliver_inner(
    subscription: &Subscription,
    pkcs8: &[u8],
    topic: &str,
    payload: &[u8],
) -> Result<Outcome, String> {
    post(subscription, pkcs8, topic, payload).map(Outcome::of)
}
/// Post hands a notification to the subscription's service and returns the status it answered.
pub(super) fn post(
    subscription: &Subscription,
    pkcs8: &[u8],
    topic: &str,
    payload: &[u8],
) -> Result<reqwest::StatusCode, String> {
    if topic.is_empty()
        || topic.len() > 32
        || !topic
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return Err("Invalid push topic.".into());
    }
    let body = encrypt(subscription, payload)?;
    let authorization = authorization(&subscription.endpoint, pkcs8)?;
    let client = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| format!("Could not create push client: {e}"))?;
    let response = client
        .post(&subscription.endpoint)
        .header("Authorization", authorization)
        .header("Content-Encoding", "aes128gcm")
        .header("Content-Type", "application/octet-stream")
        .header("TTL", "86400")
        .header("Topic", topic)
        .header("Urgency", "high")
        .body(body)
        .send()
        .map_err(|e| {
            // The address stays out of it, and what lies under the error says what happened.
            let e = e.without_url();
            let mut cause: &dyn std::error::Error = &e;
            while let Some(under) = cause.source() {
                cause = under;
            }
            format!("Could not reach the push service: {cause}")
        })?;
    Ok(response.status())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validation_and_signing() {
        let sub = Subscription {
            endpoint: "http://127.0.0.1:1234/x".into(),
            keys: Keys {
                p256dh: URL_SAFE_NO_PAD.encode([&[4][..], &[1; 64]].concat()),
                auth: URL_SAFE.encode([2; 16]),
            },
        };
        assert!(sub.validate().is_ok());
        let mut bad = sub.clone();
        bad.endpoint = "http://localhost/x".into();
        assert!(bad.validate().is_err());
        let key = generate_key().unwrap();
        let auth = authorization(&sub.endpoint, &key).unwrap();
        let token = auth
            .strip_prefix("vapid t=")
            .unwrap()
            .split(',')
            .next()
            .unwrap();
        let parts: Vec<_> = token.split('.').collect();
        let claims: serde_json::Value = serde_json::from_slice(&decode(parts[1]).unwrap()).unwrap();
        assert_eq!(claims["aud"], "http://127.0.0.1:1234");
        signature::UnparsedPublicKey::new(
            &signature::ECDSA_P256_SHA256_FIXED,
            decode(&public_key(&key).unwrap()).unwrap(),
        )
        .verify(
            format!("{}.{}", parts[0], parts[1]).as_bytes(),
            &decode(parts[2]).unwrap(),
        )
        .unwrap();
    }
    #[test]
    fn delivery_on_plain_thread_and_statuses() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        for (status, expected) in [(201, "delivered"), (410, "gone"), (302, "failed")] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(30)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buffer = [0; 4096];
                let header_end = loop {
                    let n = stream.read(&mut buffer).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&buffer[..n]);
                    if let Some(pos) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                let headers = String::from_utf8(bytes[..header_end].to_vec())
                    .unwrap()
                    .to_lowercase();
                assert!(headers.contains("content-encoding: aes128gcm"));
                assert!(headers.contains("topic: job_123"));
                assert!(headers.contains("authorization: vapid t="));
                let length: usize = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .unwrap()
                    .trim()
                    .parse()
                    .unwrap();
                while bytes.len() < header_end + length {
                    let n = stream.read(&mut buffer).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&buffer[..n]);
                }
                assert_eq!(bytes[header_end + 20], 65);
                write!(
                    stream,
                    "HTTP/1.1 {status} Test\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
            });
            let private = agreement::EphemeralPrivateKey::generate(
                &agreement::ECDH_P256,
                &SystemRandom::new(),
            )
            .unwrap();
            let subscription = Subscription {
                endpoint: format!("http://{address}/push"),
                keys: Keys {
                    p256dh: URL_SAFE_NO_PAD.encode(private.compute_public_key().unwrap().as_ref()),
                    auth: URL_SAFE_NO_PAD.encode([7; 16]),
                },
            };
            let result = deliver(
                subscription,
                generate_key().unwrap(),
                "job_123".into(),
                b"test".to_vec(),
            )
            .join()
            .unwrap();
            let actual = match result {
                Outcome::Delivered => "delivered",
                Outcome::Gone => "gone",
                Outcome::Failed(_) => "failed",
            };
            assert_eq!(actual, expected);
            server.join().unwrap();
        }
    }
    #[test]
    fn seal_round_trip() {
        let (shared, auth, ua, sender, salt) = ([1; 32], [2; 16], [4; 65], [5; 65], [6; 16]);
        let body = seal(&shared, &auth, &ua, &sender, &salt, b"hello").unwrap();
        let (_, cek, nonce) = derived(&shared, &auth, &ua, &sender, &salt);
        let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, &cek).unwrap());
        let mut encrypted = body[86..].to_vec();
        let plain = key
            .open_in_place(
                aead::Nonce::assume_unique_for_key(nonce.try_into().unwrap()),
                aead::Aad::empty(),
                &mut encrypted,
            )
            .unwrap();
        assert_eq!(plain, b"hello\x02");
    }
}
