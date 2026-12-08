# Progress log

Original artifact: `C:\Users\Ario\AppData\Local\rea-agents\targets\spotify-xpui`
(Spotify XPUI web-player bundle, SpotX-patched). The original was not modified;
this repo holds a separate working copy under the gitignored `assets/`.

## Source findings (2026-12-08)

- No build system, package manifest or tests exist; the artifact is shipped,
  minified output (163 JS chunks, 83 CSS, 5 HTML pages, fonts, i18n, media).
- Entry point `index.html` loads `/xpui.js` (8.1 MB), `/xpui.css` and two
  SpotX helper scripts.
- Desktop mode is selected purely from the user agent: module 50170 returns
  `Desktop` when the UA matches `/Spotify\/(?<version>.+)\s/`.
- `/client/geo-ip-country`, `/client/oauth-client-id`, `/client/sp-t-cookie`
  appear once each as pathfinder policy-input names; they are not HTTP calls.
  No `clientInfo` global and no `window.__spotify` config are consumed.
- Playback depends on Spotify's proprietary services and DRM (Widevine), which
  a WebView2 host cannot provide; this is a documented, accepted gap.

## M1 - repository scaffold and static server (done)

Done:
- new repository at `G:\rustify`, assets copied to gitignored `assets/`
- asset sync scripts (PowerShell + bash)
- `src/server.rs`: byte-faithful static serving, SPA fallback, path-traversal
  rejection, MIME map, ETag/304, single-range HTTP requests, HEAD support
- `tests/serve.rs`: sha256 fidelity for index/xpui.js/helpers/fonts/locales,
  SPA fallback vs 404, traversal rejection, 304 revalidation, range requests
- `src/main.rs`: CLI (`--root`, `RUSTIFY_ASSET_ROOT`)

Test results (2026-12-08):
- `cargo test`: 7 unit + 8 integration tests pass, 0 failures
- sha256 byte-equality confirmed for index.html, xpui.js, both SpotX helpers,
  a font, a locale and an SVG

Known issues:
- Static-only milestone: no desktop window yet, UI is opened manually.
- Windows `link.exe` from Git for Windows shadows the MSVC linker unless the
  MSVC `bin\Hostx64\x64` directory is first on `PATH`.

Next: M2 - WebView2 shell (wry/tao) with persistent profile, asset server
embedded in the app, Desktop-mode UA switch, external-link handling, window
state, single instance.


## M2 - WebView2 desktop shell (done)

Done:
- `src/shell.rs`: tao event loop + wry WebView2 with a persistent profile in
  `%LOCALAPPDATA%\rustify\webview2`
- Desktop-mode user agent (`... Spotify/1.2.70.4 `) so `xpui.js` module 50170
  selects the CEF host code path
- `ESPERANTO_SHIM` initialization script installed on `about:blank` before
  navigation (wry navigates before running builders, so `load_url` is deferred)
- esperanto RPC bridge: big-endian length framing decoded, service/method names
  logged; real responses for `DesktopPlatformInfo/GetPlatformInfo` (context,
  device/installation ids, client version, capabilities) and
  `HostsProvider/host` (dealer `wss://dealer.g2.spotify.com:443`, spclient)
- window: custom icon `res/secret-icon.ico` (window + exe resources via
  `winresource`), title `rustify`, min size 800x600, size/position persisted in
  `%LOCALAPPDATA%\rustify\window-state.txt`
- single instance: named mutex, second launch restores/foregrounds the window
- external links open in the default browser (`ShellExecuteW`)
- main.rs: single-instance check before the asset server starts

Test results (2026-12-08):
- `cargo build` clean (no warnings)
- `cargo test`: 6 unit + 8 integration tests pass, 0 failures
- runtime: app launches, window title `rustify`, esperanto traffic reaches the
  shim, platform-info/hosts handshakes satisfied, second instance exits with
  "already running" and foregrounds the existing window

Known issues:
- `TransportError: Token is currently unavailable.` - the dealer transport
  requires a genuine Spotify access token from login5; the shell cannot mint
  one, so the player UI stops at its own error boundary. Playback, browse
  content and account features need Spotify's proprietary auth + DRM
  (Widevine), which is out of scope for this reimplementation.
- Persisting window state fires on every resize/move; acceptable for now.

Next: M3 - end-to-end verification pass, gap report vs. the original artifact,
release build, checkpoint tag.
