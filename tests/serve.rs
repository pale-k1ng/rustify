use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use sha2::{Digest, Sha256};

fn asset_root() -> Option<PathBuf> {
    let candidate = std::env::var_os("SPOTIFY_XPUI_SRC")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets"));
    if candidate.join("index.html").is_file() {
        Some(candidate)
    } else {
        None
    }
}

fn sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

struct Harness {
    base: String,
}

fn start() -> Option<Harness> {
    let root = asset_root()?;
    let cfg = rustify::server::Config::new(root).ok()?;
    let running = rustify::server::spawn(cfg).ok()?;
    let base = running.url();
    std::mem::forget(running);
    Some(Harness { base })
}

fn get(url: &str) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let response = ureq::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .get(url)
        .call();
    match response {
        Ok(resp) => {
            let status = resp.status();
            let headers = resp
                .headers_names()
                .into_iter()
                .filter_map(|name| resp.header(&name).map(|value| (name, value.to_string())))
                .collect();
            let mut body = Vec::new();
            resp.into_reader().read_to_end(&mut body).unwrap();
            (status, headers, body)
        }
        Err(ureq::Error::Status(code, resp)) => {
            let headers = resp
                .headers_names()
                .into_iter()
                .filter_map(|name| resp.header(&name).map(|value| (name, value.to_string())))
                .collect();
            let mut body = Vec::new();
            resp.into_reader().read_to_end(&mut body).unwrap();
            (code, headers, body)
        }
        Err(err) => panic!("request failed: {err}"),
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

#[test]
fn serves_index_byte_identical() {
    let Some(h) = start() else { return };
    let (status, headers, body) = get(&format!("{}/", h.base));
    assert_eq!(status, 200);
    assert_eq!(
        header(&headers, "content-type").unwrap_or(""),
        "text/html; charset=utf-8"
    );
    let expected = std::fs::read(asset_root().unwrap().join("index.html")).unwrap();
    assert_eq!(sha256(&body), sha256(&expected));
    assert_eq!(body.len(), expected.len());
}

#[test]
fn serves_large_bundle_byte_identical() {
    let Some(h) = start() else { return };
    let (status, headers, body) = get(&format!("{}/xpui.js", h.base));
    assert_eq!(status, 200);
    assert_eq!(
        header(&headers, "content-type").unwrap_or(""),
        "text/javascript; charset=utf-8"
    );
    let expected = std::fs::read(asset_root().unwrap().join("xpui.js")).unwrap();
    assert_eq!(sha256(&body), sha256(&expected));
}

#[test]
fn serves_helper_scripts_byte_identical() {
    let Some(h) = start() else { return };
    for name in [
        "spotx-helper/checkVersion.js",
        "spotx-helper/sectionBlock.js",
    ] {
        let (status, _, body) = get(&format!("{}/{}", h.base, name));
        assert_eq!(status, 200, "{name}");
        let expected = std::fs::read(asset_root().unwrap().join(name)).unwrap();
        assert_eq!(sha256(&body), sha256(&expected), "{name}");
    }
}

#[test]
fn serves_fonts_and_locales() {
    let Some(h) = start() else { return };
    for (name, content_type) in [
        ("fonts/SpotifyMixUI-Regular.woff2", "font/woff2"),
        ("i18n/en.json", "application/json; charset=utf-8"),
        ("images/equaliser-green.svg", "image/svg+xml"),
    ] {
        let (status, headers, body) = get(&format!("{}/{}", h.base, name));
        assert_eq!(status, 200, "{name}");
        assert_eq!(
            header(&headers, "content-type").unwrap_or(""),
            content_type,
            "{name}"
        );
        let expected = std::fs::read(asset_root().unwrap().join(name)).unwrap();
        assert_eq!(sha256(&body), sha256(&expected), "{name}");
    }
}

#[test]
fn spa_fallback_and_404() {
    let Some(h) = start() else { return };
    let (status, _, body) = get(&format!("{}/collection/tracks", h.base));
    assert_eq!(status, 200);
    let index = std::fs::read(asset_root().unwrap().join("index.html")).unwrap();
    assert_eq!(sha256(&body), sha256(&index));

    let (status, _, _) = get(&format!("{}/missing-chunk-9999.js", h.base));
    assert_eq!(status, 404);
}

#[test]
fn rejects_traversal() {
    let Some(h) = start() else { return };
    for path in ["/../Cargo.toml", "/%2e%2e/Cargo.toml", "/..%5cCargo.toml"] {
        let (status, _, _) = get(&format!("{}{}", h.base, path));
        assert!((400..500).contains(&status), "{path} -> {status}");
    }
}

#[test]
fn etag_revalidation_returns_304() {
    let Some(h) = start() else { return };
    let (status, headers, _) = get(&format!("{}/index.html", h.base));
    assert_eq!(status, 200);
    let etag = header(&headers, "etag").unwrap().to_string();

    let resp = ureq::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .get(&format!("{}/index.html", h.base))
        .set("If-None-Match", &etag)
        .call();
    let status = match resp {
        Ok(resp) => resp.status(),
        Err(ureq::Error::Status(code, _)) => code,
        Err(err) => panic!("request failed: {err}"),
    };
    assert_eq!(status, 304);
}

#[test]
fn range_requests_return_partial_content() {
    let Some(h) = start() else { return };
    let resp = ureq::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .get(&format!("{}/xpui.js", h.base))
        .set("Range", "bytes=0-99")
        .call()
        .expect("range request");
    assert_eq!(resp.status(), 206);
    let full = std::fs::read(asset_root().unwrap().join("xpui.js")).unwrap();
    assert_eq!(
        resp.header("content-range").unwrap(),
        format!("bytes 0-99/{}", full.len())
    );
    let mut body = Vec::new();
    resp.into_reader().read_to_end(&mut body).unwrap();
    assert_eq!(body.len(), 100);
    assert_eq!(body, &full[..100]);
}
