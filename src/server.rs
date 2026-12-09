//! Static asset server for the XPUI bundle.
//!
//! Behaviour is kept close to what the Spotify desktop shell does:
//! project files are served from the asset root at `/`, unknown
//! extension-less paths fall back to `index.html` (SPA routing), unknown
//! asset-like paths return 404, and files are streamed byte-for-byte.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

use crate::session::{Session, SharedSession};

const WORKER_THREADS: usize = 4;
const INDEX_FILE: &str = "index.html";

#[derive(Debug, Clone)]
pub struct Config {
    pub root: PathBuf,
    pub cache_control_static: String,
    pub cache_control_html: String,
    pub session: SharedSession,
    pub login_url: String,
}

impl Config {
    pub fn new(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        let root = root.canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                format!("asset root is not a directory: {}", root.display()),
            ));
        }
        Ok(Self {
            root,
            cache_control_static: "public, max-age=3600".into(),
            cache_control_html: "no-cache".into(),
            session: Arc::new(Mutex::new(Session::default())),
            login_url: String::new(),
        })
    }

    pub fn with_session(mut self, session: SharedSession, login_url: String) -> Self {
        self.session = session;
        self.login_url = login_url;
        self
    }
}

fn bind(port: u16) -> io::Result<Server> {
    Server::http(format!("127.0.0.1:{port}"))
        .map_err(|err| io::Error::new(io::ErrorKind::AddrInUse, err.to_string()))
}

pub struct RunningServer {
    pub addr: SocketAddr,
    stop: Arc<AtomicBool>,
    server: Arc<Server>,
    workers: Vec<thread::JoinHandle<()>>,
}

impl RunningServer {
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.server.unblock();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

/// Start the asset server on an ephemeral loopback port.
pub fn spawn(cfg: Config) -> io::Result<RunningServer> {
    spawn_on(cfg, 0)
}

/// Start on a preferred loopback port. A stable port keeps the page origin
/// constant across launches so WebView2's HTTP cache cannot serve responses
/// whose CORS headers were minted for a previous origin; if the port is taken
/// we fall back to an ephemeral one.
pub fn spawn_on(cfg: Config, preferred_port: u16) -> io::Result<RunningServer> {
    let server = match bind(preferred_port) {
        Ok(server) => server,
        Err(err) if preferred_port != 0 => {
            eprintln!(
                "rustify: port {preferred_port} unavailable ({err}); using an ephemeral port"
            );
            bind(0)?
        }
        Err(err) => return Err(err),
    };
    let server = Arc::new(server);
    let addr = server.server_addr().to_ip().ok_or_else(|| {
        io::Error::new(io::ErrorKind::AddrNotAvailable, "server is not bound to IP")
    })?;

    let stop = Arc::new(AtomicBool::new(false));
    let cfg = Arc::new(cfg);
    let mut workers = Vec::with_capacity(WORKER_THREADS);

    for _ in 0..WORKER_THREADS {
        let server = Arc::clone(&server);
        let stop = Arc::clone(&stop);
        let cfg = Arc::clone(&cfg);
        workers.push(thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                match server.recv() {
                    Ok(request) => handle(request, &cfg),
                    Err(_) => break,
                }
            }
        }));
    }

    Ok(RunningServer {
        addr,
        stop,
        server,
        workers,
    })
}

fn handle(request: Request, cfg: &Config) {
    if let Err(err) = dispatch(request, cfg) {
        eprintln!("request failed: {err}");
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Route {
    Index,
    File(PathBuf),
    NotFound,
    BadRequest,
}

fn dispatch(request: Request, cfg: &Config) -> io::Result<()> {
    if std::env::var_os("RUSTIFY_LOG_REQUESTS").is_some() {
        eprintln!("request: {} {}", request.method().as_str(), request.url());
    }
    if request.url().split(['?', '#']).next() == Some("/__session") {
        return respond_session(request, cfg);
    }
    if request.url().starts_with("/__proxy/") {
        return handle_proxy(request);
    }
    let method = request.method().clone();
    if !(method == Method::Get || method == Method::Head) {
        return respond_text(request, 405, "method not allowed");
    }
    let head_only = method == Method::Head;
    let raw_url = request.url().to_string();
    let path = raw_url.split(['?', '#']).next().unwrap_or("/");

    let route = match resolve_route(path, &cfg.root) {
        Ok(route) => route,
        Err(()) => {
            return respond_text(request, 400, "bad request");
        }
    };

    match route {
        Route::Index => serve_file(request, &cfg.root.join(INDEX_FILE), head_only, cfg, true),
        Route::File(path) => serve_file(request, &path, head_only, cfg, false),
        Route::NotFound => respond_text(request, 404, "not found"),
        Route::BadRequest => respond_text(request, 400, "bad request"),
    }
}

/// Loopback-only session bootstrap for the page's initialization script.
/// Served from memory (or the local session file), never from the asset root.
fn respond_session(request: Request, cfg: &Config) -> io::Result<()> {
    let method = request.method().clone();
    if !(method == Method::Get || method == Method::Head) {
        return respond_text(request, 405, "method not allowed");
    }
    let session = cfg.session.lock().unwrap();
    let body = serde_json::json!({
        "token": session.token,
        "username": session.username,
        "expiresAt": session.expires_at,
        "loginError": session.login_error,
        "loginUrl": cfg.login_url,
    })
    .to_string();
    let response = Response::from_string(body)
        .with_header(header("Content-Type", "application/json; charset=utf-8"))
        .with_header(header("Cache-Control", "no-store"));
    finish(request, response)
}

fn handle_proxy(mut request: Request) -> io::Result<()> {
    let raw_url = request.url().to_string();
    let Some((host, rest)) = proxy_target(&raw_url) else {
        return respond_text(request, 404, "unknown proxy target");
    };
    if rest.is_empty()
        || rest.contains(['\r', '\n', ' '])
        || rest.to_ascii_lowercase().contains("..")
    {
        return respond_text(request, 400, "bad request");
    }
    let target = format!("https://{host}/{rest}");

    let mut body = Vec::new();
    request
        .as_reader()
        .take(8 * 1024 * 1024)
        .read_to_end(&mut body)?;

    let method = request.method().as_str().to_string();
    let mut upstream = proxy_agent().request(&method, &target);
    for header in request.headers() {
        let name = header.field.as_str().as_str();
        if is_hop_header(name) {
            continue;
        }
        upstream = upstream.set(name, header.value.as_str());
    }

    let result = if matches!(method.as_str(), "GET" | "HEAD" | "DELETE" | "OPTIONS") && body.is_empty()
    {
        upstream.call()
    } else {
        upstream.send_bytes(&body)
    };
    let response = match result {
        Ok(response) | Err(ureq::Error::Status(_, response)) => response,
        Err(err) => {
            eprintln!("proxy request to {host} failed: {err}");
            return respond_text(request, 502, "upstream error");
        }
    };

    let status = response.status();
    let length = response
        .header("content-length")
        .and_then(|value| value.parse::<usize>().ok());
    let mut headers = Vec::new();
    for name in response.headers_names() {
        if is_hop_header(&name) || name.eq_ignore_ascii_case("content-length") {
            continue;
        }
        let value = response.header(&name).unwrap_or("");
        if let Ok(header) = Header::from_bytes(name.as_bytes(), value.as_bytes()) {
            headers.push(header);
        }
    }

    let reply = Response::new(StatusCode(status), headers, response.into_reader(), length, None);
    request.respond(reply)
}

/// Loopback proxy for Spotify endpoints that the bundle calls with browser
/// fetch/XHR. The page origin is `http://127.0.0.1:<port>`, so the upstream
/// hosts are reached through this same-origin path; the page's own headers
/// (including its bearer token) are forwarded unchanged.
fn proxy_target(url: &str) -> Option<(&'static str, &str)> {
    const PREFIXES: [(&str, &str); 3] = [
        ("/__proxy/spclient/", "spclient.wg.spotify.com"),
        ("/__proxy/api/", "api.spotify.com"),
        ("/__proxy/partner/", "api-partner.spotify.com"),
    ];
    for (prefix, host) in PREFIXES {
        if let Some(rest) = url.strip_prefix(prefix) {
            return Some((host, rest));
        }
    }
    None
}

fn is_hop_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "host"
            | "connection"
            | "content-length"
            | "transfer-encoding"
            | "accept-encoding"
            | "origin"
            | "referer"
            | "expect"
            | "upgrade"
            | "keep-alive"
            | "te"
            | "trailer"
    ) || name.to_ascii_lowercase().starts_with("proxy-")
}

fn proxy_agent() -> &'static ureq::Agent {
    use std::sync::OnceLock;
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(15))
            .timeout_write(Duration::from_secs(30))
            .timeout_read(Duration::from_secs(90))
            .build()
    })
}

/// Resolve a request path to a route inside `root`.
///
/// Unknown paths without a file extension fall back to the SPA entry point,
/// matching the single-page app's client-side router. Path traversal,
/// absolute paths, backslashes and NUL bytes are rejected outright.
fn resolve_route(url_path: &str, root: &Path) -> Result<Route, ()> {
    let decoded = percent_decode(url_path)?;
    if decoded.contains('\0') || decoded.contains('\\') {
        return Ok(Route::BadRequest);
    }

    let mut components: Vec<String> = Vec::new();
    for part in decoded.split('/') {
        match part {
            "" | "." => continue,
            ".." => {
                if components.pop().is_none() {
                    return Ok(Route::BadRequest);
                }
            }
            other => components.push(other.to_string()),
        }
    }

    if components.is_empty() {
        return Ok(Route::Index);
    }

    let mut candidate = root.to_path_buf();
    for part in &components {
        if Path::new(part).components().count() != 1
            || !matches!(
                Path::new(part).components().next(),
                Some(Component::Normal(_))
            )
        {
            return Ok(Route::BadRequest);
        }
        candidate.push(part);
    }

    if candidate.is_file() {
        let canonical = candidate.canonicalize().map_err(|_| ())?;
        if !canonical.starts_with(root) {
            return Ok(Route::BadRequest);
        }
        return Ok(Route::File(canonical));
    }

    if Path::new(components.last().unwrap()).extension().is_some() {
        Ok(Route::NotFound)
    } else {
        Ok(Route::Index)
    }
}

fn percent_decode(input: &str) -> Result<String, ()> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                if i + 2 >= bytes.len() {
                    return Err(());
                }
                let hi = hex(bytes[i + 1]).ok_or(())?;
                let lo = hex(bytes[i + 2]).ok_or(())?;
                out.push((hi << 4) | lo);
                i += 3;
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| ())
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn serve_file(
    request: Request,
    path: &Path,
    head_only: bool,
    cfg: &Config,
    is_index: bool,
) -> io::Result<()> {
    let metadata = match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => metadata,
        _ => return respond_text(request, 404, "not found"),
    };
    let size = metadata.len();
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .unwrap_or(Duration::ZERO);
    let etag = format!("W/\"{:x}-{:x}\"", size, modified.as_nanos());

    let content_type = content_type_for(path);
    let cache_control = if is_index {
        &cfg.cache_control_html
    } else {
        &cfg.cache_control_static
    };

    if let Some(if_none_match) = header_value(&request, "If-None-Match") {
        if if_none_match.split(',').any(|part| part.trim() == etag) {
            let response = Response::empty(StatusCode(304))
                .with_header(header("ETag", &etag))
                .with_header(header("Cache-Control", cache_control));
            return finish(request, response);
        }
    }

    let range = header_value(&request, "Range").and_then(|value| parse_range(&value, size));
    let (status, start, len) = match range {
        Some(Ok((start, end))) => (206, start, end - start + 1),
        Some(Err(())) => {
            let response = Response::empty(StatusCode(416))
                .with_header(header("Content-Range", &format!("bytes */{size}")));
            return finish(request, response);
        }
        None => (200, 0, size),
    };

    let mut headers = vec![
        header("Content-Type", &content_type),
        header("Content-Length", &len.to_string()),
        header("ETag", &etag),
        header("Cache-Control", cache_control),
        header("Accept-Ranges", "bytes"),
    ];
    if status == 206 {
        headers.push(header(
            "Content-Range",
            &format!("bytes {}-{}/{}", start, start + len - 1, size),
        ));
    }

    if head_only {
        let response =
            Response::empty(StatusCode(status)).with_header(header("Content-Type", &content_type));
        let mut response = response;
        for extra in headers.into_iter().skip(1) {
            response.add_header(extra);
        }
        return finish(request, response);
    }

    let mut file = File::open(path)?;
    if start > 0 {
        file.seek(SeekFrom::Start(start))?;
    }
    let mut body = Vec::with_capacity(len as usize);
    file.take(len).read_to_end(&mut body)?;

    let mut response = Response::from_data(body).with_status_code(StatusCode(status));
    for extra in headers {
        response.add_header(extra);
    }
    finish(request, response)
}

/// Parse a single `bytes=` range. Returns `Some(Err)` for syntactically valid
/// but unsatisfiable ranges (416), and `None` when the header is absent or
/// unsupported (serve the whole file).
fn parse_range(value: &str, size: u64) -> Option<Result<(u64, u64), ()>> {
    let spec = value.strip_prefix("bytes=")?.trim();
    if spec.contains(',') {
        return None;
    }
    let (start, end) = spec.split_once('-')?;
    if size == 0 {
        return Some(Err(()));
    }
    if start.is_empty() {
        let suffix: u64 = end.trim().parse().ok()?;
        if suffix == 0 {
            return Some(Err(()));
        }
        let start = size.saturating_sub(suffix);
        return Some(Ok((start, size - 1)));
    }
    let start: u64 = start.trim().parse().ok()?;
    if start >= size {
        return Some(Err(()));
    }
    let end = if end.trim().is_empty() {
        size - 1
    } else {
        end.trim().parse::<u64>().ok()?.min(size - 1)
    };
    if end < start {
        return Some(Err(()));
    }
    Some(Ok((start, end)))
}

fn respond_text(request: Request, status: u16, body: &str) -> io::Result<()> {
    let response = Response::from_string(body)
        .with_status_code(StatusCode(status))
        .with_header(header("Content-Type", "text/plain; charset=utf-8"))
        .with_header(header("Cache-Control", "no-store"));
    finish(request, response)
}

fn finish(request: Request, response: Response<impl Read + Send>) -> io::Result<()> {
    request.respond(response)
}

fn header(name: &str, value: &str) -> Header {
    Header::from_bytes(name.as_bytes(), value.as_bytes()).expect("valid static header")
}

fn header_value(request: &Request, name: &str) -> Option<String> {
    request
        .headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str().to_string())
}

fn content_type_for(path: &Path) -> String {
    let ext = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "html" => "text/html; charset=utf-8".into(),
        "js" => "text/javascript; charset=utf-8".into(),
        "css" => "text/css; charset=utf-8".into(),
        "json" => "application/json; charset=utf-8".into(),
        "woff2" => "font/woff2".into(),
        "woff" => "font/woff".into(),
        "webp" => "image/webp".into(),
        "png" => "image/png".into(),
        "jpg" | "jpeg" => "image/jpeg".into(),
        "gif" => "image/gif".into(),
        "svg" => "image/svg+xml".into(),
        "ico" => "image/x-icon".into(),
        "mp3" => "audio/mpeg".into(),
        "webm" => "video/webm".into(),
        "mp4" => "video/mp4".into(),
        "txt" => "text/plain; charset=utf-8".into(),
        "xml" => "text/xml; charset=utf-8".into(),
        _ => mime_guess::from_path(path)
            .first_raw()
            .unwrap_or("application/octet-stream")
            .to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        std::env::temp_dir()
    }

    #[test]
    fn decodes_percent_escapes() {
        assert_eq!(percent_decode("/a%20b.js").unwrap(), "/a b.js");
        assert!(percent_decode("/a%2").is_err());
        assert!(percent_decode("/a%zz").is_err());
    }

    #[test]
    fn root_is_index() {
        assert_eq!(resolve_route("/", &root()).unwrap(), Route::Index);
    }

    #[test]
    fn traversal_is_rejected() {
        assert_eq!(
            resolve_route("/../etc/passwd", &root()).unwrap(),
            Route::BadRequest
        );
        assert_eq!(
            resolve_route("/%2e%2e/secret", &root()).unwrap(),
            Route::BadRequest
        );
        assert_eq!(
            resolve_route("/..%5csecret", &root()).unwrap(),
            Route::BadRequest
        );
    }

    #[test]
    fn extensionless_missing_is_index() {
        assert_eq!(
            resolve_route("/collection/tracks", &root()).unwrap(),
            Route::Index
        );
    }

    #[test]
    fn missing_asset_is_404() {
        assert_eq!(
            resolve_route("/definitely-missing.js", &root()).unwrap(),
            Route::NotFound
        );
    }

    #[test]
    fn parses_ranges() {
        assert_eq!(parse_range("bytes=0-9", 100), Some(Ok((0, 9))));
        assert_eq!(parse_range("bytes=90-", 100), Some(Ok((90, 99))));
        assert_eq!(parse_range("bytes=-10", 100), Some(Ok((90, 99))));
        assert_eq!(parse_range("bytes=200-", 100), Some(Err(())));
        assert_eq!(parse_range("bytes=0-1,2-3", 100), None);
    }
}
