# rustify host contract (what the XPUI bundle expects from its native shell)

Everything below was derived from the shipped bundle (`assets/xpui.js`,
1.2.70.4, SpotX-patched) and verified against a running WebView2 host.
It is the reference for what `src/shell.rs` implements and what is still
missing. Nothing here bypasses Spotify authentication or DRM.

## 1. Two native bindings, not one

The desktop shell installs **two** independent bridges on `window`:

| Binding | Purpose | Transport |
| --- | --- | --- |
| `executeEsperantoCall` / `cancelEsperantoCall` | protobuf RPC + push streams to native services | binary framing |
| `sendCosmosRequest` / `cancelCosmosRequest` | HTTP-like requests, including native `sp://` services and SUB push channels | JSON in / JSON out |

Missing either one is fatal at startup:

- no Esperanto -> the bundle throws before rendering (module `EsperantoTransport`).
- no Cosmos -> `TypeError: this.send is not a function` inside
  `createCoreExtensionVideoCoordinator` (xpui.js module 838 builds
  `new CosmosResolver(window.sendCosmosRequest, window.cancelCosmosRequest)`),
  which trips the React error boundary ("Something went wrong / RELOAD PAGE").
  This was the actual cause of the app never getting past the error screen.

The bundle also self-installs `window.getCosmosMessages` /
`window.getEsperantoMessages` (traffic debug helpers) when absent, so those
need no host implementation.

## 2. Esperanto framing

`executeEsperantoCall(options)` where `options` is a single object:

```
{ request: ArrayBuffer, persistent: boolean, onSuccess(buf), onFailure(code, message) }
```

`request` layout (all lengths big-endian int32):

```
[4 len][service utf8][4 len][method utf8][4 len][protobuf payload]
```

- returns an opaque handle; `cancelEsperantoCall(handle)` cancels.
- `onSuccess` must receive an `ArrayBuffer` (anything else is rejected as
  "invalid payload"); for `persistent: true` it may be called repeatedly.
- `onFailure(code, message)` rejects the caller's promise.

### Services answered with real protobuf

| Service / method | Reply shape |
| --- | --- |
| `DesktopPlatformInfo/GetPlatformInfo` | locale, platform, OS version, context info (device id, client id `65b708073fc0480ea92a077233ca87bd`, client version), capability flags |
| `HostsProvider/host` | `{1: host string}`; request `{1: serviceType}` with `0 = BACKEND_RPC` (webgate), `1 = BACKEND_STREAMING` (dealer). **The host string must include its scheme** (`https://spclient.wg.spotify.com:443`, `wss://dealer.g2.spotify.com:443`): the bundle only strips a trailing `:443`, so a bare hostname becomes a scheme-less relative URL and requests land on the local server (observed as `POST /spclient.wg.spotify.comremote-config-resolver/...` -> 405). |
| `AccessTokenClient/getToken` | `{1: token{1: token, 2: type("Bearer"), 3: expiresAt{1: seconds}}, 2: error{...}}`. Returning `error` (or no token) makes the provider yield `null` = anonymous. |
| `DesktopLogin/GetSessionState` | `{1: hasActiveSession bool, 2: username}`; `false` makes `getUser()` return null (logged-out path). |
| `Prefs/Get`, `GetAll`, `Sub`, `SubAll`, `Set`, `Create` | response = repeated `1: {1: key, 2: value}` where value is a oneof `{1: int64 number, 2: bool, 3: string}`. Requests carry repeated `1: key` strings (empty = all). Host keeps a persistent store (localStorage) and pushes updates to `Sub`/`SubAll` subscribers. |
| `ProductState/GetValues`, `SubValues` | response = repeated `1: {1: key, 2: value string}`; empty request keys = all. |
| `ProductState/PutValues`, `PutValuesSync`, `PutOverridesValues`, `DelOverridesValues` | request = repeated `1: {1: key, 2: value}` (Del: repeated keys). Host merges into a values map + overrides map (overrides win), persists, and notifies `SubValues` subscribers. |

### Streams accepted and kept open

`DesktopNavigation/SubscribeNavigation`, `SubscribeDeepLink`,
`DesktopLifecycle/NotifyViewLoaded`, `PubSub/addOnPushedMessageForIdent`,
`YourLibraryService/StreamAll`, `AccessTokenClient/onPermanentError`,
`onTokenCleared`, `DesktopUpdateUi/*`, `ads.State/PutState`.
The host acknowledges them; delivering real push data requires Spotify's
dealer/login5 backend.

## 3. Cosmos contract

`sendCosmosRequest({ request, persistent, onSuccess, onFailure })`:

- `request` is a **JSON string**: `{ method, uri, headers, body }`
  (`method` in GET/HEAD/POST/PUT/DELETE/PATCH/SUB; `body` already stringified).
- `onSuccess` receives a **JSON string**: `{ status, headers, body }` where
  `body` is the *raw response text*; the client does `JSON.parse(body)` unless
  it is `""` (then `{}`). Non-JSON bodies therefore surface as failures.
- `persistent: true` (method `SUB`) is a push channel: the host may call
  `onSuccess` many times; the first call also resolves the caller's promise.
- returns a handle for `cancelCosmosRequest(handle)`.

### URI handling

- `https://...` -> issued from the page with `fetch` (WebView2 network stack).
- `sp://...` -> native desktop services, implemented by the host:

| URI | Methods | Host behaviour |
| --- | --- | --- |
| `sp://messages/v1/container/control` | SUB | push channel, kept open (idle until the host has a control message) |
| `sp://videoplayer/v1/commands` | SUB | push channel, kept open |
| `sp://desktop/v1/clipboard` | GET / PUT | in-memory clipboard (`{data: ...}`) |
| `sp://internal/v1/latest_messages` | GET | `[]` (traffic debug helper) |
| `sp://desktop/v1/browse_for_folder` | POST | `{path: null}` (no native folder picker yet) |
| `sp://auth/v1/session_transfer_token` | GET | 501 - requires login5 session transfer |
| other `sp://` | any | 404 |

## 4. Network path

Default: requests leave through **WebView2's own network stack** with
`--disable-web-security --disable-site-isolation-trials` (separate
`webview2-direct` profile). Spotify's edge (Google frontend) intermittently
returns 403 HTML pages to non-browser TLS clients, so a native HTTP proxy is
not reliable; the browser stack is what the original desktop host effectively
uses.

`RUSTIFY_PROXY=1` restores the same-origin loopback proxy
(`/__proxy/{spclient,api,partner}/...` in `src/server.rs`) which removes CORS
but inherits the TLS-fingerprint problem. Kept for diagnostics.

The desktop UA (`... Chrome/126... Spotify/1.2.70.4 `) is required: xpui.js
selects its desktop runtime branch via `/Spotify\/(?<version>.+)\s/`.

## 5. Error taxonomy (observed, with causes)

| Symptom | Cause | Status |
| --- | --- | --- |
| `this.send is not a function` -> error boundary | missing `sendCosmosRequest` | **fixed** (Cosmos shim) |
| `POST /spclient.wg.spotify.comremote-config-resolver/...` 405 | `HostsProvider` returned scheme-less webgate host | **fixed** (scheme added) |
| CORS preflight failures to spclient | loopback origin not allowed | **fixed** (direct mode / proxy) |
| Google-frontend 403 HTML on API calls | non-browser TLS fingerprint via ureq proxy | avoided by direct mode |
| `WebSocket ... dealer ... HTTP Authentication failed` | access token expired/invalid | credential-gated |
| `TransportError: Token provider returned the same token twice` | static token cannot be refreshed | credential-gated (refresh deliberately not implemented) |
| `UNKNOWN_OWNER` event rejections | analytics events sent while no logged-in owner exists | credential-gated, non-fatal |
| `Request URL cannot be blank` | endpoint derived from a config fetch that 401ed | credential-gated, non-fatal |
| `fetchBroadcastStatus` unhandled rejection | social-session fetch 401 | credential-gated, non-fatal |
| EME robustness / PlayReady warnings | WebView2 EME probing | benign |

With a valid token the credential-gated rows are expected to clear; playback
additionally needs Spotify's DRM licensing (Widevine L3 / PlayReady are
available in WebView2, the license server is not reachable without a session).

## 6. Session notice

When a token is supplied, the host probes `GET /v1/me` from the page after
startup. On 401/403 it shows a dismissible rustify-branded notice (top right,
auto-hides after 20 s) explaining that the token expired and how to refresh it.
Without this, an expired token is indistinguishable from a broken app: the
bundle renders skeleton loaders forever. The notice needs
`display:block !important` because the bundle's CSS hides stray `body > div`
elements.

## 7. Diagnostics (all gitignored, token-safe)

- `RUSTIFY_LOG_REQUESTS=1` - server logs method + path of every local request.
- CDP (`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9223`):
  `target/stacks.mjs` (exception stacks), `target/cosmos.mjs` (Cosmos traffic),
  `target/state.mjs` (visible text + Esperanto call log), `target/shot.mjs`
  (page screenshot), `target/eval.mjs` (arbitrary page expression),
  `target/ui-test.sh` (combined smoke test).
- In-page capture arrays: `__rustify_calls`, `__rustify_log`,
  `__rustify_capture` (ProductState/RemoteConfig/Prefs payloads, base64,
  capped), `__rustify_cosmos` (method/uri/status, **no headers or bodies**).
- All capture scripts redact `access_token`, `token=` and bearer values;
  tokens are never printed, persisted or committed.

## 8. Still proprietary / out of scope

- login5 (username/password, QR login) and token refresh: native Spotify code.
- dealer push payloads, ProductState values derived from a real session.
- DRM license acquisition for playback.
- `sp://auth/v1/session_transfer_token` (needs a live login5 session).
## 9. Login flow (M5, WIP)

- `GET /__session` (loopback only) returns `{token, username, expiresAt,
  loginError, loginUrl}` with `Cache-Control: no-store`. The page init script
  reads it synchronously into `window.__rustify_session`.
- Login overlay (app origin only) offers `loginUrl` =
  `https://accounts.spotify.com/en/login?continue=https%3A%2F%2Fopen.spotify.com%2F`.
  Spotify's OAuth `/authorize` is currently broken server-side (rejects its
  own web-player redirect_uri), so the first-party continue flow is used.
- Navigation handler: visiting `accounts.spotify.com` arms `login_pending`;
  landing on `open.spotify.com` while armed sends `CaptureSession` to the
  event loop, which evaluates `session::capture_script(nonce)`.
- Capture script hooks `window.fetch` on the web player origin, takes bearer
  tokens from the player's own requests, verifies with `/v1/me` (401/403 =
  anonymous, keep watching; 429 = honour Retry-After), then posts
  `{type:"spotify-session", nonce, token, username, refresh, expiresIn}` over
  `window.ipc`. The host checks the nonce, saves the session, reloads the app.
- `expiresIn: 0` means unknown expiry (opaque tokens); the session notice and
  re-login overlay cover later rejection.
- Credentials never enter the repository, logs, or test output.
