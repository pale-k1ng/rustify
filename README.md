# rustify

# WORK IN PROGRESS
# WORK IN PROGRESS
# WORK IN PROGRESS

**THIS PROJECT IS NOT FINISHED. IT IS AN ACTIVE WORK IN PROGRESS.**
**Expect broken paths, missing features and rough edges. Login, token
refresh and playback are still being worked on. Do not treat this as a
release.**

A lightweight Rust host for the Spotify XPUI web-player bundle.

The original artifact is a shipped, minified web bundle (not source code).
`rustify` re-hosts it faithfully in Rust:

- serves every XPUI asset byte-for-byte with correct MIME types, ETag
  revalidation, HTTP range support and SPA fallback
- opens the UI in a WebView2 window (tao + wry) with a persistent profile,
  the Spotify desktop user agent, an Esperanto bridge shim, window-state
  persistence, single-instance enforcement and external links in the browser
- ships with its own icon and uses the name `rustify` throughout (window
  title, process, resources); the Spotify desktop UA string is retained only
  because `xpui.js` requires it to select the desktop code path

## Current status

The shell boots and **the real XPUI UI renders**: navigation, search, library,
home and the player bar. The host implements both native bindings the bundle
requires (Esperanto protobuf RPC and the Cosmos JSON transport, including
`sp://` desktop services) plus Prefs/ProductState stores. An in-app login
screen (WIP) hands off to Spotify's own web login and adopts the resulting
session; without a session, content stays skeleton-loaded. Token refresh and
DRM licensing remain Spotify-proprietary; see `docs/HOST_CONTRACT.md` for the
full host contract and `docs/PROGRESS.md` for the gap report.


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

## Login and runtime session (WIP)

The app shows a rustify login screen when no session is present. "Log in with
Spotify" opens Spotify's own accounts login in the same window; after login
the host adopts the web player's session token and reloads the UI. The session
is stored only in `%LOCALAPPDATA%\rustify\session.json` - never in the
repository, never in logs.

A token you supply at runtime still overrides the stored login:

```powershell
$env:RUSTIFY_SPOTIFY_TOKEN = "<your access token>"
$env:RUSTIFY_SPOTIFY_USERNAME = "<your username>"   # optional
cargo run -- --root assets
```

Spotify access tokens expire after about an hour, so for a longer session keep
the token in a file and point rustify at it (also never committed):

```powershell
$env:RUSTIFY_SPOTIFY_TOKEN_FILE = "$env:TEMP\spotify-token.txt"
cargo run -- --root assets
```

Without a session the app shows its login screen. See `docs/AUTH_AND_PLAYBACK.md`
for the full auth, Esperanto RPC and playback/DRM investigation.

Set `RUSTIFY_PROXY=1` to route Spotify calls through the built-in loopback
proxy instead of the direct WebView2 network path.

## Build and run

```bash
cargo run -- --root assets   # opens the rustify window (port 20518)
cargo run -- --root assets --web-mode   # serve only
cargo run -- --root assets --no-window  # serve only
cargo run -- --root assets --port 0     # ephemeral port override
```

## Tests

```bash
cargo test
```

Tests are skipped automatically when `assets/` is absent.

## Layout

- `src/server.rs` - static asset server
- `src/shell.rs` - WebView2 shell, Esperanto shim, single instance, window state
- `src/main.rs` - entry point
- `res/secret-icon.ico` - application/window icon
- `tests/serve.rs` - HTTP conformance and byte-fidelity tests
- `docs/PROGRESS.md` - milestone log, test results, known issues
- `docs/HOST_CONTRACT.md` - native binding contract (Esperanto, Cosmos, sp://)
- `docs/AUTH_AND_PLAYBACK.md` - auth, RPC map and playback/DRM findings



## palce holder not real stuff


<p align="center">
  <img src="https://www.x-cmd.com/draw/explore?type=bar&title=Commits+by+day&t=primer&unit=mg&labels=idle%2Cplaying&series=spotify%3A347%2C357&series=rustify%3A148%2C155" alt="Commits by day" />
</p>


## Star History

<a href="https://www.star-history.com/?repos=pale-k1ng%2Frustify&type=timeline&legend=top-left">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=pale-k1ng/rustify&type=timeline&theme=dark&legend=top-left" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=pale-k1ng/rustify&type=timeline&legend=top-left" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=pale-k1ng/rustify&type=timeline&legend=top-left" />
 </picture>
</a>
