//! WebView2 shell that hosts the locally served XPUI bundle.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tao::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Icon, Window, WindowBuilder};
use wry::{NewWindowResponse, WebContext, WebViewBuilder};
#[cfg(windows)]
use wry::WebViewBuilderExtWindows;

use crate::session::{self, SharedSession};

pub struct Options {
    pub url: String,
    pub desktop_mode: bool,
    pub data_dir: PathBuf,
    pub session: SharedSession,
    pub session_path: PathBuf,
}

enum UserEvent {
    CaptureSession,
    SessionReady {
        token: String,
        username: String,
        refresh: String,
        expires_in: u64,
    },
    LoginError(String),
}

/// User agent that makes the bundle select its Desktop runtime branch
/// (xpui.js module 50170 matches `/Spotify\/(?<version>.+)\s/`).
pub fn desktop_user_agent(version: &str) -> String {
    format!(
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
         Chrome/126.0.6478.234 Safari/537.36 Spotify/{version} "
    )
}

pub fn run(opts: Options) -> ! {
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let state = WindowState::load(&opts.data_dir);
    let mut builder = WindowBuilder::new()
        .with_title("rustify")
        .with_window_icon(window_icon())
        .with_inner_size(LogicalSize::new(1280.0, 800.0))
        .with_min_inner_size(LogicalSize::new(800.0, 600.0));
    if let Some(state) = state {
        builder = builder
            .with_inner_size(PhysicalSize::new(state.width, state.height))
            .with_position(PhysicalPosition::new(state.x, state.y));
    }
    let window = builder.build(&event_loop).expect("failed to create window");

    let state_path = opts
        .data_dir
        .parent()
        .map(|dir| dir.join("window-state.txt"));
    if !opts.session.lock().unwrap().token.is_empty() {
        println!("rustify: spotify session present (environment or local login)");
    }
    // Direct mode (default): requests leave through WebView2's own network
    // stack with web security off, so Spotify endpoints see a Chrome client
    // and browser CORS no longer applies. Spotify's edge rejects
    // non-browser TLS clients (Google frontend 403s), which makes a native
    // HTTP proxy unreliable. RUSTIFY_PROXY=1 restores the loopback proxy.
    let use_proxy = std::env::var("RUSTIFY_PROXY")
        .map(|value| value == "1" || value.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let profile_dir = if use_proxy {
        opts.data_dir.clone()
    } else {
        opts.data_dir.with_file_name("webview2-direct")
    };
    let mut context = WebContext::new(Some(profile_dir));
    let mut init_script = format!(
        "{SESSION_SHIM}\n{ESPERANTO_SHIM}\n{COSMOS_SHIM}\n{SESSION_NOTICE_SHIM}\n{LOGIN_OVERLAY_SHIM}"
    );
    if use_proxy {
        init_script.push_str(PROXY_SHIM);
    }
    let browser_args = if use_proxy {
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
         --autoplay-policy=no-user-gesture-required"
    } else {
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
         --autoplay-policy=no-user-gesture-required \
         --disable-web-security --disable-site-isolation-trials"
    };
    let nonce = session::new_nonce();
    let login_pending = Arc::new(AtomicBool::new(false));
    let nav_proxy = proxy.clone();
    let nav_pending = login_pending.clone();
    let ipc_proxy = proxy.clone();
    let ipc_nonce = nonce.clone();
    let mut builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_initialization_script(&init_script)
        .with_additional_browser_args(browser_args)
        .with_navigation_handler(move |url| {
            // Landing on the web player after visiting accounts means the
            // first-party login flow finished (or a remember-me session was
            // picked up). The host then reads the session from the player's
            // own traffic. Without the accounts visit this is just a restored
            // tab or stray navigation and must not start a capture.
            if url.starts_with("https://accounts.spotify.com/") {
                nav_pending.store(true, Ordering::SeqCst);
            }
            if url.starts_with(session::WEB_PLAYER_ORIGIN) && nav_pending.load(Ordering::SeqCst) {
                let _ = nav_proxy.send_event(UserEvent::CaptureSession);
            }
            url.starts_with("http://") || url.starts_with("https://") || url.starts_with("about:")
        })
        .with_ipc_handler(move |request| {
            let Ok(value) = serde_json::from_str::<serde_json::Value>(request.body()) else {
                return;
            };
            if value["nonce"].as_str() != Some(ipc_nonce.as_str()) {
                return;
            }
            let event = match value["type"].as_str().unwrap_or("") {
                "spotify-session" => UserEvent::SessionReady {
                    token: value["token"].as_str().unwrap_or("").to_string(),
                    username: value["username"].as_str().unwrap_or("").to_string(),
                    refresh: value["refresh"].as_str().unwrap_or("").to_string(),
                    expires_in: value["expiresIn"].as_u64().unwrap_or(3600),
                },
                "login-error" => UserEvent::LoginError(
                    value["message"]
                        .as_str()
                        .unwrap_or("unknown login error")
                        .to_string(),
                ),
                _ => return,
            };
            let _ = ipc_proxy.send_event(event);
        })
        .with_new_window_req_handler(|url, _features| {
            open_external(&url);
            NewWindowResponse::Deny
        });
    if opts.desktop_mode {
        let version =
            std::env::var("RUSTIFY_SPOTIFY_VERSION").unwrap_or_else(|_| "1.2.70.4".to_string());
        builder = builder.with_user_agent(desktop_user_agent(&version));
    }

    let webview = builder.build(&window).expect("failed to create webview");
    webview.load_url(&opts.url).expect("failed to load app");

    let app_url = opts.url.clone();
    let shared = opts.session.clone();
    let session_path = opts.session_path.clone();
    let loop_pending = login_pending.clone();
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(user_event) => match user_event {
                UserEvent::CaptureSession => {
                    let _ = webview.evaluate_script(&session::capture_script(&nonce));
                }
                UserEvent::SessionReady {
                    token,
                    username,
                    refresh,
                    expires_in,
                } => {
                    let mut session = shared.lock().unwrap();
                    session.token = token;
                    session.username = username;
                    session.refresh_token = refresh;
                    // Opaque tokens carry no expiry; 0 means "unknown".
                    session.expires_at = if expires_in > 0 {
                        session::now_secs() + expires_in
                    } else {
                        0
                    };
                    session.login_error.clear();
                    session::save(&session_path, &session);
                    drop(session);
                    loop_pending.store(false, Ordering::SeqCst);
                    println!("rustify: spotify login completed");
                    let _ = webview.load_url(&app_url);
                }
                UserEvent::LoginError(message) => {
                    eprintln!("rustify: login failed: {message}");
                    loop_pending.store(false, Ordering::SeqCst);
                    shared.lock().unwrap().login_error = message;
                    let _ = webview.load_url(&app_url);
                }
            },
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                save_window_state(state_path.as_deref(), &window);
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent {
                event: WindowEvent::Resized(_) | WindowEvent::Moved(_),
                ..
            } => save_window_state(state_path.as_deref(), &window),
            _ => {}
        }
    })
}

struct WindowState {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

impl WindowState {
    fn load(data_dir: &Path) -> Option<Self> {
        let path = data_dir.parent()?.join("window-state.txt");
        let text = fs::read_to_string(path).ok()?;
        let mut parts = text.split_whitespace().map(|part| part.parse::<i64>().ok());
        let x = parts.next()?? as i32;
        let y = parts.next()?? as i32;
        let width = parts.next()?? as u32;
        let height = parts.next()?? as u32;
        if width < 800 || height < 600 {
            return None;
        }
        Some(Self {
            x,
            y,
            width,
            height,
        })
    }

    fn save(&self, path: &Path) {
        let _ = fs::write(
            path,
            format!("{} {} {} {}", self.x, self.y, self.width, self.height),
        );
    }
}

fn save_window_state(path: Option<&Path>, window: &Window) {
    let Some(path) = path else { return };
    let Ok(position) = window.outer_position() else {
        return;
    };
    let size = window.inner_size();
    WindowState {
        x: position.x,
        y: position.y,
        width: size.width,
        height: size.height,
    }
    .save(path);
}

/// Named-mutex single-instance guard. Returns `None` when another instance
/// already owns the mutex (the existing window is brought to the front).
#[cfg(windows)]
pub struct SingleInstance(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for SingleInstance {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: handle came from CreateMutexW and is closed exactly once.
            unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
        }
    }
}

#[cfg(windows)]
pub fn acquire_single_instance() -> Option<SingleInstance> {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;

    let name: Vec<u16> = "Local\\rustify-xpui-instance\0".encode_utf16().collect();
    // SAFETY: valid NUL-terminated name; no security attributes requested.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if handle.is_null() {
        return Some(SingleInstance(handle));
    }
    // SAFETY: GetLastError is thread-local and safe to read after the call.
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // SAFETY: closing the handle we just opened; the other instance keeps its own.
        unsafe { windows_sys::Win32::Foundation::CloseHandle(handle) };
        focus_existing_window();
        return None;
    }
    Some(SingleInstance(handle))
}

#[cfg(windows)]
fn focus_existing_window() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
    };

    let title: Vec<u16> = "rustify\0".encode_utf16().collect();
    // SAFETY: class name is null (any class), title is a valid NUL-terminated string.
    let hwnd = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
    if !hwnd.is_null() {
        // SAFETY: hwnd comes from FindWindowW; ShowWindow/SetForegroundWindow are
        // best-effort UI calls with no memory safety requirements.
        unsafe {
            ShowWindow(hwnd, SW_RESTORE);
            SetForegroundWindow(hwnd);
        }
    }
}

/// Fetches the host-held session from the loopback server before the bundle
/// runs. Synchronous XHR keeps `window.__rustify_session` ready for every
/// other shim and for XPUI's own token bootstrap. Guarded to the app origin:
/// the same init script also runs on Spotify's login pages, where it must be
/// a no-op so no session data ever reaches those origins.
const SESSION_SHIM: &str = r#"
(() => {
  if (location.hostname !== "127.0.0.1" && location.hostname !== "localhost") return;
  window.__rustify_session = { token: "", username: "", expiresAt: 0, loginError: "", loginUrl: "" };
  try {
    const xhr = new XMLHttpRequest();
    xhr.open("GET", "/__session", false);
    xhr.send();
    if (xhr.status === 200) {
      const s = JSON.parse(xhr.responseText);
      window.__rustify_session = {
        token: s.token || "",
        username: s.username || "",
        expiresAt: s.expiresAt || 0,
        loginError: s.loginError || "",
        loginUrl: s.loginUrl || "",
      };
    }
  } catch (_) {}
})();
"#;

/// Login screen shown over the XPUI skeleton when no session token exists.
/// The button navigates the WebView to Spotify's real accounts login; the
/// host intercepts the OAuth redirect, exchanges the code, and reloads the
/// app with a live session.
const LOGIN_OVERLAY_SHIM: &str = r#"
(() => {
  if (location.hostname !== "127.0.0.1" && location.hostname !== "localhost") return;
  const s = window.__rustify_session || {};
  let dismissed = false;
  const build = () => {
    if (dismissed || document.getElementById("__rustify_login") || !document.body) return;
    const overlay = document.createElement("div");
    overlay.id = "__rustify_login";
    overlay.setAttribute("style",
      "position:fixed;inset:0;z-index:2147483646;display:flex !important;" +
      "visibility:visible !important;align-items:center;justify-content:center;" +
      "background:rgba(0,0,0,.72)");
    const card = document.createElement("div");
    card.setAttribute("style",
      "width:340px;padding:32px 28px;border-radius:12px;background:#181818;" +
      "border:1px solid #333;color:#fff;font:14px/1.5 system-ui,sans-serif;" +
      "text-align:center;box-shadow:0 12px 48px rgba(0,0,0,.6)");
    const title = document.createElement("div");
    title.textContent = "rustify";
    title.setAttribute("style", "font-size:24px;font-weight:700;margin-bottom:6px");
    const sub = document.createElement("div");
    sub.textContent = "Log in to load your library, playlists and playback.";
    sub.setAttribute("style", "color:#b3b3b3;margin-bottom:20px;font-size:13px");
    card.appendChild(title);
    card.appendChild(sub);
    if (s.loginError) {
      const err = document.createElement("div");
      err.textContent = s.loginError;
      err.setAttribute("style", "color:#f15e6c;font-size:12px;margin-bottom:14px;word-break:break-word");
      card.appendChild(err);
    }
    const login = document.createElement("button");
    login.textContent = "Log in with Spotify";
    login.setAttribute("style",
      "display:block;width:100%;padding:12px;border:none;border-radius:999px;" +
      "background:#1db954;color:#000;font-weight:700;font-size:14px;cursor:pointer");
    login.addEventListener("click", () => { if (s.loginUrl) location.href = s.loginUrl; });
    const skip = document.createElement("button");
    skip.textContent = "Continue without logging in";
    skip.setAttribute("style",
      "display:block;width:100%;margin-top:10px;padding:10px;border:none;" +
      "background:transparent;color:#b3b3b3;font-size:12px;cursor:pointer;text-decoration:underline");
    skip.addEventListener("click", () => { dismissed = true; overlay.remove(); });
    card.appendChild(login);
    card.appendChild(skip);
    overlay.appendChild(card);
    document.body.appendChild(overlay);
  };
  window.__rustify_show_login = () => { dismissed = false; build(); };
  const usable = s.token && (!s.expiresAt || s.expiresAt * 1000 > Date.now());
  if (usable) return;
  if (document.body) build();
  else document.addEventListener("DOMContentLoaded", build);
  setTimeout(build, 1500);
  setTimeout(build, 4000);
})();
"#;

/// Routes Spotify HTTP endpoints through the loopback proxy. A native host
/// talks to these endpoints without CORS; the WebView page cannot, so the
/// requests are rewritten to the same-origin `/__proxy/...` paths served by
/// `server.rs`. The page's headers (including its bearer token) are forwarded
/// unchanged; nothing is logged.
const PROXY_SHIM: &str = r#"
(() => {
  if (location.hostname !== "127.0.0.1" && location.hostname !== "localhost") return;
  const routes = [
    ["https://spclient.wg.spotify.com/", "/__proxy/spclient/"],
    ["https://api.spotify.com/", "/__proxy/api/"],
    ["https://api-partner.spotify.com/", "/__proxy/partner/"],
  ];
  const rewrite = (url) => {
    if (typeof url !== "string") return null;
    for (const [remote, local] of routes) {
      if (url.startsWith(remote)) return location.origin + local + url.slice(remote.length);
    }
    return null;
  };
  const originalFetch = window.fetch;
  if (originalFetch) {
    window.fetch = function (input, init) {
      try {
        if (typeof input === "string") {
          const swapped = rewrite(input);
          if (swapped) return originalFetch.call(this, swapped, init);
        } else if (input instanceof Request) {
          const swapped = rewrite(input.url);
          if (swapped) return originalFetch.call(this, new Request(swapped, input));
        }
      } catch (_) {}
      return originalFetch.call(this, input, init);
    };
  }
  const originalOpen = XMLHttpRequest.prototype.open;
  XMLHttpRequest.prototype.open = function (method, url, ...rest) {
    try {
      const swapped = typeof url === "string" ? rewrite(url) : null;
      if (swapped) url = swapped;
    } catch (_) {}
    return originalOpen.call(this, method, url, ...rest);
  };
})();
"#;

/// Spotify's desktop shell exposes a second native binding besides Esperanto:
/// `sendCosmosRequest`/`cancelCosmosRequest` (xpui.js module 838). Most HTTP
/// traffic - including the video coordinator's SUB stream - goes through it,
/// and without the binding startup dies with `this.send is not a function`.
/// The contract is JSON in (`{method, uri, headers, body}`) and JSON out
/// (`{status, headers, body}` where body is the raw response text). Requests
/// are issued from the page itself so they use WebView2's network stack.
const COSMOS_SHIM: &str = r#"
(() => {
  if (location.hostname !== "127.0.0.1" && location.hostname !== "localhost") return;
  if (window.sendCosmosRequest) return;
  window.__rustify_cosmos = [];
  let seq = 0;
  const pending = new Map();
  let clipboard = null;
  // `sp://` URIs are native desktop services, not HTTP endpoints. SUB channels
  // are push streams that stay open until the host has something to deliver.
  const nativeCosmos = (method, uri, body) => {
    if (!uri.startsWith("sp://")) return null;
    const path = uri.slice(5);
    if (method === "SUB") return "idle";
    if (path.startsWith("desktop/v1/clipboard")) {
      if (method === "PUT" || method === "POST") {
        try { clipboard = JSON.parse(body); } catch (_) { clipboard = body; }
        return { status: 200, body: "{}" };
      }
      return { status: 200, body: JSON.stringify({ data: clipboard }) };
    }
    if (path.startsWith("internal/v1/latest_messages")) return { status: 200, body: "[]" };
    if (path.startsWith("desktop/v1/browse_for_folder")) {
      return { status: 200, body: JSON.stringify({ path: null }) };
    }
    if (path.startsWith("auth/v1/session_transfer_token")) return { status: 501, body: "" };
    return { status: 404, body: "" };
  };
  const record = (entry) => {
    if (window.__rustify_cosmos.length < 400) window.__rustify_cosmos.push(entry);
  };
  window.sendCosmosRequest = function (options) {
    const { request, persistent, onSuccess, onFailure } = options || {};
    const id = ++seq;
    let req;
    try {
      req = JSON.parse(request);
    } catch (err) {
      setTimeout(() => { try { onFailure(-1, "invalid cosmos request"); } catch (_) {} }, 0);
      return id;
    }
    const method = String(req.method || "GET").toUpperCase();
    const uri = String(req.uri || "");
    const headers = req.headers || {};
    const controller = new AbortController();
    pending.set(id, controller);
    record({
      id,
      method,
      uri: uri.split("?")[0],
      persistent: !!persistent,
      hasAuth: !!(headers.authorization || headers.Authorization),
      at: Date.now(),
      status: "pending",
    });
    const entry = window.__rustify_cosmos[window.__rustify_cosmos.length - 1];
    const native = nativeCosmos(method, uri, req.body);
    if (native === "idle") {
      if (entry) entry.status = "open";
      return id;
    }
    if (native) {
      if (entry) entry.status = native.status;
      pending.delete(id);
      setTimeout(() => {
        try {
          onSuccess(JSON.stringify({ status: native.status, headers: {}, body: native.body }));
        } catch (_) {}
      }, 0);
      return id;
    }
    const init = {
      method: method === "SUB" ? "GET" : method,
      headers,
      signal: controller.signal,
    };
    const body = req.body;
    if (body !== undefined && body !== null && body !== "" &&
        method !== "GET" && method !== "HEAD" && method !== "SUB") {
      init.body = typeof body === "string" ? body : JSON.stringify(body);
    }
    (async () => {
      try {
        if (!uri) throw new Error("cosmos request without uri");
        const response = await fetch(uri, init);
        const text = await response.text();
        const responseHeaders = {};
        response.headers.forEach((value, key) => { responseHeaders[key] = value; });
        if (entry) entry.status = response.status;
        pending.delete(id);
        onSuccess(JSON.stringify({ status: response.status, headers: responseHeaders, body: text }));
      } catch (err) {
        if (entry) entry.status = "error";
        pending.delete(id);
        try { onFailure(-1, String((err && err.message) || err)); } catch (_) {}
      }
    })();
    return id;
  };
  window.cancelCosmosRequest = function (id) {
    const controller = pending.get(id);
    if (controller) {
      controller.abort();
      pending.delete(id);
    }
  };
})();
"#;

/// Host-level notice shown only when the supplied session token is rejected by
/// Spotify. Without it an expired token looks like a broken app: the bundle
/// renders its skeleton loaders forever while every content request 401s.
const SESSION_NOTICE_SHIM: &str = r#"
(() => {
  if (location.hostname !== "127.0.0.1" && location.hostname !== "localhost") return;
  const token = (window.__rustify_session || {}).token;
  if (!token) return;
  const show = (status) => {
    const el = document.createElement("div");
    el.textContent = "rustify: Spotify rejected the session token (HTTP " + status +
      "). It has probably expired - restart rustify and log in again.";
    el.setAttribute("style",
      "position:fixed;top:10px;right:10px;z-index:2147483647;max-width:420px;" +
      "display:block !important;visibility:visible !important;" +
      "padding:10px 14px;border-radius:8px;background:#242424;color:#e8e8e8;" +
      "font:12px/1.5 system-ui,sans-serif;border:1px solid #3a3a3a;cursor:pointer;" +
      "box-shadow:0 4px 16px rgba(0,0,0,.5)");
    el.title = "Click to dismiss";
    el.addEventListener("click", () => el.remove());
    document.body.appendChild(el);
    setTimeout(() => el.remove(), 20000);
  };
  setTimeout(() => {
    fetch("https://api.spotify.com/v1/me", { headers: { Authorization: "Bearer " + token } })
      .then((r) => {
        if ((r.status === 401 || r.status === 403) && document.body) {
          show(r.status);
          if (window.__rustify_show_login) window.__rustify_show_login();
        }
      })
      .catch(() => {});
  }, 4000);
})();
"#;

/// The XPUI bundle calls native CEF bindings that Spotify's desktop shell
/// installs (`xpui.js` `EsperantoTransport`). Without them startup throws
/// before rendering. The shim reports an unsupported transport so callers can
/// degrade instead of crashing; real Esperanto traffic requires Spotify's
/// proprietary gateway and authentication.
const ESPERANTO_SHIM: &str = r#"
(() => {
  if (location.hostname !== "127.0.0.1" && location.hostname !== "localhost") return;
  window.__rustify_init = "ok";
  window.__rustify_calls = 0;
  window.__rustify_log = [];
  window.__rustify_capture = [];
  const capturedServices = ["ProductState", "DesktopRemoteConfig", "DesktopUpdateUi", "Prefs"];
  const toBase64 = (bytes) => {
    let out = "";
    for (let i = 0; i < bytes.length; i += 0x8000) {
      out += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
    }
    return btoa(out);
  };
  if (window.executeEsperantoCall) return;
  let seq = 0;

  const varint = (value) => {
    const out = [];
    let n = value >>> 0;
    while (n > 127) { out.push((n & 127) | 128); n >>>= 7; }
    out.push(n);
    return out;
  };
  const tag = (field, wire) => varint((field << 3) | wire);
  const str = (field, value) => {
    const bytes = new TextEncoder().encode(value);
    return [...tag(field, 2), ...varint(bytes.length), ...bytes];
  };
  const uint = (field, value) => [...tag(field, 0), ...varint(value)];
  const msg = (field, body) => [...tag(field, 2), ...varint(body.length), ...body];
  const session = () => window.__rustify_session || {};
  const tokenReply = () => {
    const token = session().token;
    if (!token) return [];
    const expiresAt = Math.floor(Date.now() / 1000) + 3600;
    const tokenMessage = [...str(1, token), ...str(2, "Bearer"), ...msg(3, uint(1, expiresAt))];
    return msg(1, tokenMessage);
  };
  const sessionReply = () => {
    const { username } = session();
    return username ? [...uint(1, 1), ...str(2, username)] : [];
  };
  const readString = (view, offset) => {
    const len = view.getInt32(offset, false);
    const bytes = new Uint8Array(view.buffer, view.byteOffset + offset + 4, len);
    return [new TextDecoder().decode(bytes), offset + 4 + len];
  };

  // Generic protobuf field reader for request payloads (varint / length-delimited).
  const fieldsOf = (bytes) => {
    const out = [];
    let pos = 0;
    const varint = () => {
      let value = 0, shift = 0;
      while (pos < bytes.length) {
        const b = bytes[pos++];
        value |= (b & 127) << shift;
        if (!(b & 128)) break;
        shift += 7;
      }
      return value >>> 0;
    };
    while (pos < bytes.length) {
      const key = varint();
      const field = key >>> 3, wire = key & 7;
      if (wire === 2) {
        const len = varint();
        out.push({ field, wire, bytes: bytes.subarray(pos, pos + len) });
        pos += len;
      } else if (wire === 0) {
        out.push({ field, wire, value: varint() });
      } else {
        break;
      }
    }
    return out;
  };
  const text = (bytes) => new TextDecoder().decode(bytes);
  const keysOf = (payload) =>
    fieldsOf(payload).filter((f) => f.field === 1 && f.wire === 2).map((f) => text(f.bytes));
  const pairsOf = (payload) =>
    fieldsOf(payload)
      .filter((f) => f.field === 1 && f.wire === 2)
      .map((f) => {
        const inner = fieldsOf(f.bytes);
        const k = inner.find((x) => x.field === 1 && x.wire === 2);
        const v = inner.find((x) => x.field === 2 && x.wire === 2);
        return [k ? text(k.bytes) : "", v ? text(v.bytes) : ""];
      })
      .filter(([k]) => k);

  const load = (key, fallback) => {
    try { return JSON.parse(localStorage.getItem(key)) || fallback; } catch (_) { return fallback; }
  };
  const save = (key, value) => {
    try { localStorage.setItem(key, JSON.stringify(value)); } catch (_) {}
  };
  // Prefs value is a oneof {1: int64 number, 2: bool, 3: string}.
  const prefs = load("rustify:prefs", { language: { string: "en" } });
  const productValues = load("rustify:product-values", {});
  const productOverrides = load("rustify:product-overrides", {});
  const mergedProduct = () => Object.assign({}, productValues, productOverrides);

  const streams = [];
  const notify = (service, method, bytes) => {
    for (const s of streams) {
      if (s.service === service && s.method === method) {
        try { s.onSuccess(new Uint8Array(bytes).buffer); } catch (_) {}
      }
    }
  };
  const prefValueBytes = (v) => {
    if (!v) return [];
    if (typeof v.string === "string") return str(3, v.string);
    if (typeof v.bool === "boolean") return uint(2, v.bool ? 1 : 0);
    if (typeof v.number === "number") return uint(1, v.number);
    return [];
  };
  const prefsReply = (keys) => {
    const names = keys && keys.length ? keys : Object.keys(prefs);
    const out = [];
    for (const k of names) {
      const v = prefs[k];
      if (v) out.push(...msg(1, [...str(1, k), ...msg(2, prefValueBytes(v))]));
    }
    return out;
  };
  const prefEntriesOf = (payload) =>
    fieldsOf(payload)
      .filter((f) => f.field === 1 && f.wire === 2)
      .map((f) => {
        const inner = fieldsOf(f.bytes);
        const k = inner.find((x) => x.field === 1 && x.wire === 2);
        const v = inner.find((x) => x.field === 2 && x.wire === 2);
        if (!k) return null;
        const value = {};
        if (v) {
          for (const g of fieldsOf(v.bytes)) {
            if (g.field === 1 && g.wire === 0) value.number = g.value;
            else if (g.field === 2 && g.wire === 0) value.bool = !!g.value;
            else if (g.field === 3 && g.wire === 2) value.string = text(g.bytes);
          }
        }
        return [text(k.bytes), value];
      })
      .filter(Boolean);
  const productReply = (keys) => {
    const all = mergedProduct();
    const names = keys && keys.length ? keys : Object.keys(all);
    const out = [];
    for (const k of names) {
      const v = all[k];
      if (typeof v === "string") out.push(...msg(1, [...str(1, k), ...str(2, v)]));
    }
    return out;
  };

  const randomHex = () => {
    const bytes = new Uint8Array(16);
    (window.crypto || {}).getRandomValues ? window.crypto.getRandomValues(bytes) : bytes.fill(1);
    return Array.from(bytes).map((b) => b.toString(16).padStart(2, "0")).join("");
  };
  let deviceId = "";
  try { deviceId = localStorage.getItem("rustify:device-id") || ""; } catch (_) {}
  if (!deviceId) {
    deviceId = randomHex();
    try { localStorage.setItem("rustify:device-id", deviceId); } catch (_) {}
  }
  const clientVersion = "1.2.70.4";
  const clientVersionInt = 1002070004;
  const contextInfo = [
    ...str(1, deviceId),
    ...str(2, "rustify"),
    ...str(3, "WebView2"),
    ...str(4, "10.0.26200"),
    ...str(5, "Win32_x86_64"),
    ...str(6, "65b708073fc0480ea92a077233ca87bd"),
    ...str(7, clientVersion),
    ...uint(8, clientVersionInt),
    ...str(9, deviceId),
  ];
  const platformInfo = [
    ...str(1, "en"),
    ...str(4, "Win32_x86_64"),
    ...str(5, "10.0.26200"),
    ...msg(6, contextInfo),
    ...msg(8, [...uint(2, 1), ...uint(3, 1), ...uint(5, 1)]),
    ...str(9, clientVersion),
    ...str(10, "Windows"),
    ...str(11, ""),
  ];
  // Hosts must carry their scheme: the bundle only strips the ":443" suffix
  // (xpui.js endpoint resolution), so a bare host becomes a relative URL.
  const hosts = (serviceType) =>
    str(1, serviceType === 1 ? "wss://dealer.g2.spotify.com:443" : "https://spclient.wg.spotify.com:443");

  window.executeEsperantoCall = function (options) {
    window.__rustify_calls++;
    const { request, persistent, onSuccess, onFailure } = options || {};
    const id = ++seq;
    let label = "?";
    let reply = [];
    try {
      const bytes = request instanceof ArrayBuffer
        ? new Uint8Array(request)
        : new Uint8Array(request.buffer, request.byteOffset, request.byteLength);
      const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
      const [service, afterService] = readString(view, 0);
      const [method, afterMethod] = readString(view, afterService);
      const payloadLen = view.getInt32(afterMethod, false);
      const payload = new Uint8Array(bytes.buffer, bytes.byteOffset + afterMethod + 4, payloadLen);
      label = service + "/" + method + (persistent ? " (stream)" : "");

      if (window.__rustify_capture.length < 200) {
        const short = service.slice(service.lastIndexOf(".") + 1);
        if (capturedServices.includes(short)) {
          window.__rustify_capture.push({
            label,
            at: Date.now(),
            length: payload.length,
            payload: toBase64(payload.slice(0, 8192)),
          });
        }
      }

      const short = service.slice(service.lastIndexOf(".") + 1);
      const keys = keysOf(payload);
      if (service.endsWith("DesktopPlatformInfo") && method === "GetPlatformInfo") {
        reply = platformInfo;
      } else if (service.endsWith("HostsProvider") && method === "host") {
        const serviceType = payload.length >= 2 && payload[0] === 0x08 ? payload[1] : 0;
        reply = hosts(serviceType);
      } else if (service.endsWith("AccessTokenClient") && method === "getToken") {
        reply = tokenReply();
      } else if (service.endsWith("DesktopLogin") && method === "GetSessionState") {
        reply = sessionReply();
      } else if (short === "Prefs") {
        if (method === "Get") {
          reply = prefsReply(keys);
        } else if (method === "GetAll") {
          reply = prefsReply([]);
        } else if (method === "Sub" || method === "SubAll") {
          reply = prefsReply(method === "SubAll" ? [] : keys);
          streams.push({ service, method, onSuccess });
        } else if (method === "Set" || method === "Create") {
          const entries = prefEntriesOf(payload);
          for (const [k, v] of entries) prefs[k] = v;
          save("rustify:prefs", prefs);
          reply = prefsReply(entries.map(([k]) => k));
          notify(service, "Sub", prefsReply([]));
          notify(service, "SubAll", prefsReply([]));
        }
      } else if (short === "ProductState") {
        if (method === "GetValues") {
          reply = productReply(keys);
        } else if (method === "SubValues") {
          reply = productReply(keys);
          streams.push({ service, method, onSuccess });
        } else if (method === "PutValues" || method === "PutValuesSync") {
          for (const [k, v] of pairsOf(payload)) productValues[k] = v;
          save("rustify:product-values", productValues);
          notify(service, "SubValues", productReply([]));
        } else if (method === "PutOverridesValues") {
          for (const [k, v] of pairsOf(payload)) productOverrides[k] = v;
          save("rustify:product-overrides", productOverrides);
          notify(service, "SubValues", productReply([]));
        } else if (method === "DelOverridesValues") {
          for (const k of keys) delete productOverrides[k];
          save("rustify:product-overrides", productOverrides);
          notify(service, "SubValues", productReply([]));
        }
      }
    } catch (err) {
      label = "? decode:" + String(err);
    }
    window.__rustify_log.push(label);
    setTimeout(() => {
      try { onSuccess(new Uint8Array(reply).buffer); } catch (err) {
        try { onFailure(-2, "rustify: " + String(err)); } catch (_) {}
      }
    }, 0);
    return id;
  };
  window.cancelEsperantoCall = function (_id) {};
})();
"#;

fn window_icon() -> Option<Icon> {
    let bytes = include_bytes!("../res/secret-icon.ico");
    let dir = ico::IconDir::read(std::io::Cursor::new(bytes.as_slice())).ok()?;
    let entry = dir
        .entries()
        .iter()
        .max_by_key(|entry| entry.width().max(entry.height()))?;
    let image = entry.decode().ok()?;
    Icon::from_rgba(image.rgba_data().to_vec(), image.width(), image.height()).ok()
}

fn open_external(url: &str) {
    let _ = url;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        fn wide(value: &str) -> Vec<u16> {
            std::ffi::OsStr::new(value)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        }

        let operation = wide("open");
        let target = wide(url);
        // SAFETY: all pointers are valid, NUL-terminated UTF-16 buffers that
        // outlive the call; no HWND is required for URL activation.
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                operation.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
        }
    }
}
