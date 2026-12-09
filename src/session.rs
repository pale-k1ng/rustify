//! Runtime Spotify session and the OAuth PKCE login handshake.
//!
//! Credentials live only in the process environment or in a local file under
//! `%LOCALAPPDATA%\rustify` - never in the repository, never in logs.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Default)]
pub struct Session {
    pub token: String,
    pub username: String,
    pub refresh_token: String,
    pub expires_at: u64,
    pub login_error: String,
}

pub type SharedSession = Arc<Mutex<Session>>;

pub fn session_path(data_dir: &Path) -> PathBuf {
    data_dir
        .parent()
        .map(|dir| dir.join("session.json"))
        .unwrap_or_else(|| PathBuf::from("session.json"))
}

fn env_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Environment wins over the local session file so a supplied token always
/// takes precedence over a previously stored login.
pub fn load(path: &Path) -> Session {
    let mut session = read_file(path).unwrap_or_default();
    if let Some(token) = env_value("RUSTIFY_SPOTIFY_TOKEN") {
        session.token = token;
        session.refresh_token.clear();
    } else if let Some(file) = env_value("RUSTIFY_SPOTIFY_TOKEN_FILE") {
        if let Ok(text) = std::fs::read_to_string(file) {
            let token = text.trim().to_string();
            if !token.is_empty() {
                session.token = token;
                session.refresh_token.clear();
            }
        }
    }
    if let Some(username) = env_value("RUSTIFY_SPOTIFY_USERNAME") {
        session.username = username;
    }
    session
}

fn read_file(path: &Path) -> Option<Session> {
    let text = std::fs::read_to_string(path).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some(Session {
        token: value["token"].as_str().unwrap_or("").to_string(),
        username: value["username"].as_str().unwrap_or("").to_string(),
        refresh_token: value["refresh_token"].as_str().unwrap_or("").to_string(),
        expires_at: value["expires_at"].as_u64().unwrap_or(0),
        login_error: String::new(),
    })
}

pub fn save(path: &Path, session: &Session) {
    let value = serde_json::json!({
        "token": session.token,
        "username": session.username,
        "refresh_token": session.refresh_token,
        "expires_at": session.expires_at,
    });
    let _ = std::fs::write(path, value.to_string());
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Spotify's first-party login page. After a successful login (or an existing
/// remember-me session) accounts.spotify.com redirects back to the web player
/// with a live session cookie. The OAuth `/authorize` endpoint currently
/// rejects even Spotify's own web-player redirect_uri ("Not matching
/// configuration"), so the first-party continue flow is the reliable path.
pub const LOGIN_URL: &str =
    "https://accounts.spotify.com/en/login?continue=https%3A%2F%2Fopen.spotify.com%2F";

/// The web player origin the login flow lands on.
pub const WEB_PLAYER_ORIGIN: &str = "https://open.spotify.com/";

pub fn new_nonce() -> String {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).expect("system randomness unavailable");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Script evaluated in the logged-in web player document. It observes the
/// player's own authenticated requests, takes the bearer token from one of
/// them, verifies it against /v1/me (anonymous tokens are rejected), and hands
/// the session to the host over IPC with the host-issued nonce. The token
/// never touches a URL, a log line, or the repository.
pub fn capture_script(nonce: &str) -> String {
    format!(
        r#"(() => {{
  if (window.__rustify_capture_installed) return "already";
  window.__rustify_capture_installed = true;
  const nonce = {nonce};
  const originalFetch = window.fetch;
  const post = (msg) => window.ipc.postMessage(JSON.stringify(msg));
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  let settled = false;
  let verifying = false;
  const finish = (msg) => {{
    if (settled) return;
    settled = true;
    window.fetch = originalFetch;
    post(msg);
  }};
  // The player bootstraps an anonymous token first and upgrades to the user
  // token once the session cookie is accepted. /v1/me tells them apart (401
  // vs 200); 429 means rate limited, so honour Retry-After and try again.
  const verify = async (token) => {{
    if (verifying || settled) return;
    verifying = true;
    for (let attempt = 0; attempt < 5 && !settled; attempt++) {{
      let me;
      try {{
        me = await originalFetch("https://api.spotify.com/v1/me", {{
          headers: {{ Authorization: "Bearer " + token }},
        }});
      }} catch (_) {{
        break;
      }}
      if (me.ok) {{
        const profile = await me.json();
        let expiresIn = 0;
        const parts = token.split(".");
        if (parts.length === 3) {{
          try {{
            const claims = JSON.parse(atob(parts[1].replace(/-/g, "+").replace(/_/g, "/")));
            if (claims.exp) expiresIn = Math.max(0, claims.exp - Math.floor(Date.now() / 1000));
          }} catch (_) {{}}
        }}
        finish({{
          type: "spotify-session",
          nonce,
          token,
          username: profile.id || profile.display_name || "",
          refresh: "",
          expiresIn,
        }});
        return;
      }}
      if (me.status === 401 || me.status === 403) {{
        verifying = false;
        return;
      }}
      if (me.status === 429) {{
        const retryAfter = parseInt(me.headers.get("retry-after") || "3", 10);
        await sleep(Math.min(30, Math.max(2, retryAfter)) * 1000);
        continue;
      }}
      finish({{ type: "login-error", nonce, message: "could not verify Spotify session (HTTP " + me.status + ")" }});
      return;
    }}
    verifying = false;
  }};
  window.fetch = function (input, init) {{
    try {{
      let headers = (init && init.headers) || null;
      let auth = null;
      if (headers instanceof Headers) auth = headers.get("authorization");
      else if (headers) auth = headers.authorization || headers.Authorization;
      if (!auth && input instanceof Request) auth = input.headers.get("authorization");
      if (auth && /^Bearer /i.test(auth)) verify(auth.slice(7).trim());
    }} catch (_) {{}}
    return originalFetch.apply(this, arguments);
  }};
  setTimeout(() => {{
    finish({{ type: "login-error", nonce, message: "Spotify web session did not produce a usable login - try again" }});
  }}, 60000);
  const link = [...document.querySelectorAll("a")].find((a) =>
    (a.getAttribute("href") || "").startsWith("/playlist/") ||
    (a.getAttribute("href") || "").startsWith("/collection/"));
  if (link) link.click();
  return "installed";
}})()"#,
        nonce = js_string(nonce),
    )
}

fn js_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_url_is_first_party_continue_flow() {
        assert!(LOGIN_URL.starts_with("https://accounts.spotify.com/en/login?continue="));
        assert!(LOGIN_URL.contains("https%3A%2F%2Fopen.spotify.com%2F"));
    }

    #[test]
    fn capture_script_carries_nonce_and_gates_on_profile() {
        let script = capture_script("abcd1234");
        assert!(script.contains("\"abcd1234\""));
        assert!(script.contains("api.spotify.com/v1/me"));
        assert!(script.contains("spotify-session"));
        assert!(!script.contains("console.log"));
    }

    #[test]
    fn session_roundtrips_through_disk() {
        let dir = std::env::temp_dir().join(format!("rustify-session-test-{}", new_nonce()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("session.json");
        let session = Session {
            token: "t".to_string(),
            username: "u".to_string(),
            refresh_token: String::new(),
            expires_at: 42,
            login_error: String::new(),
        };
        save(&path, &session);
        // read_file, not load: load honours token environment variables and
        // an assertion on it could echo a real credential into test output.
        let loaded = read_file(&path).unwrap();
        assert_eq!(loaded.token, "t");
        assert_eq!(loaded.username, "u");
        assert_eq!(loaded.expires_at, 42);
        std::fs::remove_dir_all(&dir).ok();
    }
}
