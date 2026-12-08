# rustify

A lightweight Rust host for the Spotify XPUI web-player bundle.

The original artifact is a shipped, minified web bundle (not source code).
`rustify` re-hosts it faithfully in Rust:

- serves every XPUI asset byte-for-byte with correct MIME types, ETag
  revalidation, HTTP range support and SPA fallback
- (next milestones) reproduces the local host endpoints and opens the UI in a
  WebView2 window with a Spotify desktop user agent

## Scope and limitations

Spotify's backend, authentication and DRM are proprietary. `rustify` preserves
the UI shell and its observable behaviour; it cannot make playback work where
the original environment relied on Spotify's DRM stack. See
`docs/PROGRESS.md` for the current gap report.

## Asset bundle

The bundle is proprietary and is **not** committed. Put it in `assets/`
(or set `RUSTIFY_ASSET_ROOT` / `SPOTIFY_XPUI_SRC`):

```powershell
powershell -ExecutionPolicy Bypass -File scripts/sync-assets.ps1
```

```bash
scripts/sync-assets.sh
```

## Build and run

```bash
cargo run -- --root assets
# http://127.0.0.1:<port>/
```

## Tests

```bash
cargo test
```

Tests are skipped automatically when `assets/` is absent.

## Layout

- `src/server.rs` - static asset server
- `src/main.rs` - entry point
- `tests/serve.rs` - HTTP conformance and byte-fidelity tests
- `docs/PROGRESS.md` - milestone log, test results, known issues



## palce holder not real stuff


<p align="center">
  <img src="https://www.x-cmd.com/draw/explore?type=bar&title=Commits+by+day&t=primer&unit=mg&labels=idle%2Cplaying&series=spotify%3A347%2C357&series=rustify%3A148%2C155" alt="Commits by day" />
</p>
