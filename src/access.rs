use axum::http::{header, HeaderMap};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;

/// LOGO is Covalent's mark, drawn into the sign-in page.
const LOGO: &str = include_str!("../docs/logo.svg");

/// COOKIE names the cookie a browser carries the token in.
const COOKIE: &str = "covalent_token";

/// Token is the one secret that lets a device use this Covalent. It has no Debug, so it cannot
/// be logged by accident.
#[derive(Clone)]
pub struct Token(pub(crate) Arc<str>);

impl Token {
    /// Load reads the token kept in `data`, making a random one on first use. Deleting the
    /// file signs every device out at the next start.
    pub fn load(data: &Path) -> Result<Token, String> {
        let path = data.join("token");
        let token = match std::fs::read_to_string(&path) {
            Ok(text) => text.trim().to_owned(),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let token = fresh()?;
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&path)
                    .and_then(|mut file| file.write_all(token.as_bytes()))
                    .map_err(|e| format!("write {}: {e}", path.display()))?;
                token
            }
            Err(error) => return Err(format!("read {}: {error}", path.display())),
        };
        // Nothing slows guessing down, so a short token is refused; the characters are the
        // ones a cookie carries unchanged.
        let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
        if token.len() < 32 || !token.bytes().all(plain) {
            return Err(format!(
                "{} must hold at least 32 letters, digits, - or _; delete it and Covalent makes a new one",
                path.display()
            ));
        }
        Ok(Token(token.into()))
    }

    /// Matches compares digests, so how long it takes says nothing about the token.
    pub fn matches(&self, given: &str) -> bool {
        Sha256::digest(given) == Sha256::digest(&*self.0)
    }

    /// Admits reports whether a request carries the token, as a browser's cookie or as a
    /// bearer credential from any other client.
    pub fn admits(&self, headers: &HeaderMap) -> bool {
        let bearer = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "));
        let cookies = headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(';'))
            .filter_map(|pair| pair.trim().strip_prefix(COOKIE)?.strip_prefix('='));
        bearer
            .into_iter()
            .chain(cookies)
            .any(|given| self.matches(given))
    }

    /// Cookie signs a browser in for a year. Scripts cannot read it, and another site's
    /// requests do not carry it.
    pub fn cookie(&self, secure: bool) -> String {
        let secure = if secure { "; Secure" } else { "" };
        format!(
            "{COOKIE}={}; Path=/; Max-Age=31536000; HttpOnly; SameSite=Lax{secure}",
            self.0
        )
    }
}

/// Fresh is 32 random bytes from the system, as 43 characters.
pub(crate) fn fresh() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .map_err(|e| format!("read /dev/urandom: {e}"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Page is the sign-in page, whole: it loads nothing, since nothing else is served to a
/// browser that has not signed in. `wrong` adds a line after a token that did not match.
pub fn page(wrong: bool, next: Option<&str>) -> String {
    let wrong = if wrong {
        "<p class=\"wrong\">That is not this Covalent's token.</p>"
    } else {
        ""
    };
    // The caller permits only local chat or session paths; escape for the HTML attribute too.
    let next = next
        .map(|path| {
            format!(
                "<input type=\"hidden\" name=\"next\" value=\"{}\">",
                path.replace('&', "&amp;")
                    .replace('"', "&quot;")
                    .replace('<', "&lt;")
            )
        })
        .unwrap_or_default();
    shell(&format!(
        r#"<form method="post" action="/login">
  <label for="token">Access token</label>
  <input id="token" name="token" type="password" autocomplete="current-password" autofocus required>
  {next}
  <button>Sign in</button>
</form>
{wrong}
<p><small>Run <code>covalent token</code> on the machine Covalent runs on to see it.</small></p>
"#
    ))
}

/// Notice is a page that says one thing, for a browser that may not be signed in.
pub fn notice(title: &str, text: &str) -> String {
    let plain = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;");
    shell(&format!(
        "<p><strong>{}</strong></p>\n<p>{}</p>\n<p><a href=\"/\">Open Covalent</a></p>\n",
        plain(title),
        plain(text)
    ))
}

/// Shell is the look the pages outside the app share.
fn shell(body: &str) -> String {
    format!(
        r#"<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Covalent</title>
<style>
  :root {{
    color-scheme: light dark; font: 16px/1.5 system-ui, sans-serif;
    --bg: #ffffff; --text: #18181b; --border: #d4d2da; --fill: #2d0e44; --on: #ffffff; --ring: #5e2edc;
  }}
  @media (prefers-color-scheme: dark) {{
    :root {{ --bg: #18181b; --text: #ececef; --border: #3f3d47; --fill: #e9e1fb; --on: #18181b; --ring: #a78bfa; }}
  }}
  body {{ max-width: 22rem; margin: 14vh auto 0; padding: 0 1rem; background: var(--bg); color: var(--text); }}
  svg {{ display: block; width: 7rem; margin: 0 auto -0.5rem; }}
  h1 {{ margin: 0 0 1.5rem; text-align: center; font-size: 1.6rem; letter-spacing: -0.02em; }}
  input, button {{
    font: inherit; width: 100%; box-sizing: border-box; padding: 0.6rem 0.75rem; margin-top: 0.5rem;
    border-radius: 0.6rem;
  }}
  input {{ border: 1px solid var(--border); background: transparent; color: inherit; }}
  input:focus {{ outline: 2px solid var(--ring); outline-offset: 1px; }}
  button {{ border: 0; background: var(--fill); color: var(--on); font-weight: 600; }}
  .wrong {{ color: #c0392b; }}
  small {{ opacity: 0.7; }}
</style>
{LOGO}
<h1>Covalent</h1>
{body}</html>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn the_token_is_made_once_kept_private_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let first = Token::load(dir.path()).unwrap();
        assert_eq!(first.0.len(), 43);
        let mode = std::fs::metadata(dir.path().join("token"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(Token::load(dir.path()).unwrap().0, first.0);
    }

    #[test]
    fn a_token_that_is_short_or_would_break_a_cookie_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        for bad in ["", "short", "forty characters long but with a ; and spaces"] {
            std::fs::write(dir.path().join("token"), bad).unwrap();
            assert!(Token::load(dir.path()).is_err(), "{bad:?}");
        }
        let own = "a-token_the-owner-wrote-themselves-0123";
        std::fs::write(dir.path().join("token"), format!("{own}\n")).unwrap();
        assert_eq!(&*Token::load(dir.path()).unwrap().0, own);
    }
}
