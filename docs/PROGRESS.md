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

## M3 - auth, RPC map and playback/DRM investigation (done)

Done:
- token bridge: `RUSTIFY_SPOTIFY_TOKEN` / `RUSTIFY_SPOTIFY_USERNAME` answered
  as real `GetToken` / `GetSessionState` protobuf (runtime only, never
  persisted or committed)
- captured the full bootstrap Esperanto set: 80 calls / 45 distinct methods;
  see `docs/AUTH_AND_PLAYBACK.md`
- confirmed the bundle has no browser OAuth/PKCE login; all auth is delegated
  to native login5 (`DesktopLogin`, `AccessTokenClient`)
- probed DRM in WebView2: Widevine L3 and PlayReady supported, harmony player
  initialises and probes key systems

Test results (2026-12-08):
- `cargo build` clean, `cargo test` 6 unit + 8 integration pass
- anonymous launch unchanged (error boundary at dealer token step)
- launch with a dummy token: dealer connects to
  `wss://dealer.g2.spotify.com/?access_token=...` and Spotify returns 401;
  bridge verified up to the server check

Known issues:
- static env token cannot rotate; transport reports "same token twice" on
  renewal
- `DesktopRemoteConfig` / `ProductState` remain stubs; one HTTP request logs
  "Request URL cannot be blank" without remote config
- real-account verification not performed (no credentials available)

Next: user-token end-to-end test, real `ProductState`/`DesktopRemoteConfig`
payloads, optional refresh hook.

## M3a - token test prep and RPC payload capture (done)

Done:
- shim records ProductState/DesktopRemoteConfig/DesktopUpdateUi/Prefs request
  payloads in memory (`window.__rustify_capture`, capped, never persisted)
- decoded captured requests; documented in `docs/AUTH_AND_PLAYBACK.md` section 5
- token hygiene: only presence is logged; diagnostics redact `access_token`;
  CDP is opt-in per launch

Test results (2026-12-08):
- build clean; capture dry-run with a dummy token and anonymous mode
- pending: real-token dealer test (no token supplied to the session yet)

## M3b - real-token test and stable port (done)

Done:
- stable default loopback port 20518 (`--port` to override, ephemeral fallback
  when occupied) so WebView2's cached CORS headers cannot outlive an origin
- ran the real-token validation: token read from the environment only, never
  printed or committed
- dealer 401 loop disappeared; failure moved to spclient CORS preflight
- documented remaining failures and the loopback-proxy recommendation in
  `docs/AUTH_AND_PLAYBACK.md` section 7

Test results (2026-12-08):
- build/clippy clean; 6 unit + 8 integration tests pass
- token run: 76 Esperanto calls, getToken called twice (no renewal storm),
  UI still at error boundary (screenshot `target/token-shot4.png`)

Known issues:
- spclient preflight from the loopback origin is rejected (405/CORS); needs a
  local proxy
- DesktopRemoteConfig/ProductState stubs and the event-bus `send` errors remain
- dealer acceptance inferred, not proven (no shell-level confirmation)

## M3c - direct WebView networking (done)

Done:
- loopback proxy (`/__proxy/{spclient,api,partner}/...`) implemented and kept
  behind `RUSTIFY_PROXY=1`; it removed CORS but Spotify's edge intermittently
  returns Google-frontend 403 pages to non-browser TLS clients (ureq), so it
  is not the default path
- default mode now sends requests directly through WebView2's network stack
  (`--disable-web-security`, separate `webview2-direct` profile) so Spotify
  sees a genuine Chrome client and browser CORS stops applying; this matches
  how the original desktop host behaves
- token can also be read from `RUSTIFY_SPOTIFY_TOKEN_FILE` for easy refresh
- confirmed token expiry is the only auth blocker: inside the page (Chrome
  stack) `/v1/me` returns 401 and the dealer rejects the token, so the
  environment token is stale

Test results (2026-12-08):
- build clean; direct-mode token run: no CORS errors remain, dealer reaches
  Spotify and fails on credentials ("HTTP Authentication failed"), UI still
  at error boundary
- CDP probe (status codes only): me=401 with and without auth, spclient=401 -
  host networking verified, token expired

Known issues:
- needs a freshly issued access token (~1 h lifetime) to proceed
- `this.send is not a function`, UNKNOWN_OWNER event rejections, one 405 from
  a local request, ProductState/RemoteConfig read stubs still open

## M4 - past the error boundary: Cosmos binding + native stores (done)

Done:
- implemented `sendCosmosRequest`/`cancelCosmosRequest` (the second native
  binding; its absence was the fatal `this.send is not a function` crash):
  JSON contract, https via page fetch, `sp://` native services, idle SUB
  push channels, cancel support
- fixed `HostsProvider/host` to include the URL scheme (bundle strips only
  `:443`); removes the local 405 on remote-config-resolver
- implemented Prefs and ProductState with their real protobuf shapes,
  persistent stores and Sub/SubValues notifications
- added `RUSTIFY_LOG_REQUESTS=1` server request logging
- added a dismissible rustify notice when the supplied token is rejected
  (401/403), so an expired token no longer looks like a broken app
- documented the complete host contract in `docs/HOST_CONTRACT.md`

Test results (2026-12-08):
- build clean; 6 unit + 8 integration tests pass
- UI smoke test: real Spotify UI renders (nav/search/library/home/player bar);
  exceptions down from 70 to ~10, all remaining ones credential-gated
- Cosmos traffic: 27 requests, SUB channels open, no fetch errors
- local server sees only `GET /` (405 gone); screenshots in target/ui-*.png

Known issues:
- content stays skeleton-loaded until a valid access token is supplied
  (current environment token is expired; dealer 401 loop)
- token refresh still deliberately not implemented
- `sp://desktop/v1/browse_for_folder` returns null path (no native picker)

## M5 - in-app login screen (WIP, checkpoint 2026-12-08)

Goal: stop requiring a manually copied token. The app now shows its own login
screen and adopts a Spotify session through Spotify's first-party web login.

What landed:
- `src/session.rs`: runtime session store (`%LOCALAPPDATA%\rustify\session.json`,
  gitignored location, never logged), env overrides kept, and the login
  capture script
- login overlay shim: full-window rustify card with "Log in with Spotify" and
  "Continue without logging in"; re-shown when a stored token is expired or
  rejected
- `/__session` loopback endpoint serves the in-memory session + login URL to
  the page init script (synchronous XHR, app origin only)
- login handoff: overlay -> `accounts.spotify.com/en/login?continue=...` ->
  web player; the host navigation handler arms a capture only after an
  accounts visit, then reads the bearer token from the player's own fetch
  traffic and verifies it against `/v1/me` before adopting it
- IPC messages carry a host-issued nonce; all shims are origin-guarded to
  loopback so nothing runs on Spotify origins
- removed the OAuth PKCE path: Spotify's `/authorize` currently rejects even
  its own web-player redirect_uri ("redirect_uri: Not matching configuration"),
  so the first-party continue flow is the reliable route

Test results (2026-12-08):
- build clean; 9 unit + 8 integration tests pass
- login overlay renders and hands off to accounts.spotify.com correctly
- remember-me sessions redirect straight back to the web player (no form)
- web player traffic observed live: pathfinder/spclient 200s, user endpoints
  authenticated, Widevine application-certificate requests visible

Known issues (why this is WIP):
- end-to-end token adoption not yet confirmed: `/v1/me` verification is
  rate-limited (HTTP 429) from repeated probing, so the capture times out
  before it can confirm a user token; needs a clean retry without probe load
- Spotify web-player tokens are now opaque (not JWT), so expiry is unknown
  until Spotify rejects the token; the notice + re-login path covers that
- token refresh still deliberately not implemented
