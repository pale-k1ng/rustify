//! WebView2 shell that hosts the locally served XPUI bundle.

use std::fs;
use std::path::{Path, PathBuf};

use tao::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::{Icon, Window, WindowBuilder};
use wry::{NewWindowResponse, WebContext, WebViewBuilder};
#[cfg(windows)]
use wry::WebViewBuilderExtWindows;

pub struct Options {
    pub url: String,
    pub desktop_mode: bool,
    pub data_dir: PathBuf,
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
    let event_loop = EventLoop::new();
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
    let session = SessionConfig::from_env();
    if session.token.is_some() {
        println!("rustify: spotify session loaded from the environment (not persisted)");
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
    let mut init_script = format!("{ESPERANTO_SHIM}\n{}", session.init_script());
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
    let mut builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_initialization_script(&init_script)
        .with_additional_browser_args(browser_args)
        .with_navigation_handler(|url| {
            url.starts_with("http://") || url.starts_with("https://") || url.starts_with("about:")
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

    let _webview = builder.build(&window).expect("failed to create webview");
    _webview.load_url(&opts.url).expect("failed to load app");

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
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

/// Optional account session supplied by the user at runtime through the
/// environment. Nothing is written to disk or the repository; when absent the
/// host behaves as an anonymous client (the status quo).
struct SessionConfig {
    token: Option<String>,
    username: Option<String>,
}

impl SessionConfig {
    fn from_env() -> Self {
        fn read(name: &str) -> Option<String> {
            std::env::var(name)
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        }
        let token = read("RUSTIFY_SPOTIFY_TOKEN").or_else(|| {
            let path = read("RUSTIFY_SPOTIFY_TOKEN_FILE")?;
            let text = fs::read_to_string(path).ok()?;
            let token = text.trim().to_string();
            (!token.is_empty()).then_some(token)
        });
        Self {
            token,
            username: read("RUSTIFY_SPOTIFY_USERNAME"),
        }
    }

    fn init_script(&self) -> String {
        format!(
            "window.__rustify_session = {{ token: {}, username: {} }};",
            js_string(self.token.as_deref().unwrap_or("")),
            js_string(self.username.as_deref().unwrap_or("")),
        )
    }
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

/// Routes Spotify HTTP endpoints through the loopback proxy. A native host
/// talks to these endpoints without CORS; the WebView page cannot, so the
/// requests are rewritten to the same-origin `/__proxy/...` paths served by
/// `server.rs`. The page's headers (including its bearer token) are forwarded
/// unchanged; nothing is logged.
const PROXY_SHIM: &str = r#"
(() => {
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

/// The XPUI bundle calls native CEF bindings that Spotify's desktop shell
/// installs (`xpui.js` `EsperantoTransport`). Without them startup throws
/// before rendering. The shim reports an unsupported transport so callers can
/// degrade instead of crashing; real Esperanto traffic requires Spotify's
/// proprietary gateway and authentication.
const ESPERANTO_SHIM: &str = r#"
(() => {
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
  const hosts = (serviceType) =>
    str(1, serviceType === 1 ? "wss://dealer.g2.spotify.com:443" : "spclient.wg.spotify.com:443");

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

      if (service.endsWith("DesktopPlatformInfo") && method === "GetPlatformInfo") {
        reply = platformInfo;
      } else if (service.endsWith("HostsProvider") && method === "host") {
        const serviceType = payload.length >= 2 && payload[0] === 0x08 ? payload[1] : 0;
        reply = hosts(serviceType);
      } else if (service.endsWith("AccessTokenClient") && method === "getToken") {
        reply = tokenReply();
      } else if (service.endsWith("DesktopLogin") && method === "GetSessionState") {
        reply = sessionReply();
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
