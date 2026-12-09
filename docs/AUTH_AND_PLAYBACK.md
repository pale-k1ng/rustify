# M3 - authentication, Esperanto RPC map, playback/DRM findings

Date: 2026-12-08. Artifact: SpotX-patched Spotify XPUI 1.2.70.4 desktop bundle
(`xpui.js`, 8.1 MB minified, no sources). Shell under test: rustify M2/M3
(WebView2 126 via wry, Windows 10.0.26200).

## 1. Login / authentication

### What the bundle actually implements

`xpui.js` contains **no browser OAuth/PKCE flow** (no `code_verifier`,
`code_challenge`, `grant_type=authorization_code` or `client_id` login
constants). Account authentication is delegated to native host services over
Esperanto:

`spotify.desktop.login_esperanto.proto.DesktopLogin`

| method | kind | meaning |
| --- | --- | --- |
| `LoginWithQRCode` | stream | phone-based QR login; native host drives login5 |
| `LoginWithAccounts` | single | credentials/session import |
| `LoginWithConnect` / `ApproveConnectLogin` | stream/single | connect-to-device flow |
| `Logout` | single | clears session |
| `GetSessionState` | single | `{hasActiveSession: bool, username: string}` |

`spotify.authentication.login5.impl.proto.AccessTokenClient`

| method | response |
| --- | --- |
| `GetToken` | `{token: {token, type, expiresAt}, error?}` |
| `OnTokenCleared` | stream |
| `OnPermanentError` | stream |

Both are wrappers around Spotify's proprietary login5 stack (`login5` only
appears as this service name; the protocol/endpoint/crypto live in native
code, not the bundle).

The only other account URL in the bundle is
`sp://auth/v1/session_transfer_token` -> `accounts.spotify.com/login/ott/v2`,
which converts an **already valid** token into a web session. It cannot mint
a first token.

### Conclusion (legitimate login)

* There is no way to log in purely from XPUI content; the shipped client
  always hands QR/credentials/session state to a native login5 implementation.
* Reimplementing login5 requires Spotify client credentials and protocol
  secrets that are not part of the bundle and must not be extracted or
  embedded. **Blocked by design for a clean-room host.**
* Implemented instead: a **runtime token bridge** so the user can supply a
  token obtained with their own account through legitimate means.

### Token bridge (implemented in M3)

Environment variables, never written to disk and never committed:

```
RUSTIFY_SPOTIFY_TOKEN=<access token>          # required to act as a user
RUSTIFY_SPOTIFY_USERNAME=<account username>   # optional, makes GetSessionState report a session
```

The init script answers `GetToken` with a protobuf
`GetTokenResponse{ token{token, type:"Bearer", expiresAt{seconds}} }`
(expiry = now + 1 h) and `GetSessionState` with
`{hasActiveSession: true, username}`. When the variables are absent the host
stays anonymous and behaviour is unchanged.

Verified with a dummy (invalid) token: the dealer WebSocket now attempts
`wss://dealer.g2.spotify.com/?access_token=<token>` and Spotify answers
`HTTP Authentication failed; no valid credentials available` (401). The
bridge is wired correctly; validity is decided by Spotify.

Known limitation: the transport treats a repeated token as stale
(`TransportError: Token provider returned the same token twice.`) and asks
for renewal. An env-provided static token cannot be rotated; a session lasts
one token lifetime and reconnect-after-expiry needs a new token/restart. A
refresh hook (token file or IPC command) would be the next step if wanted.

## 2. Esperanto RPC requirements (observed at bootstrap)

80 calls, 45 distinct service/method pairs, captured from `__rustify_log`
with a real window. Grouped by current host handling:

### Answered with meaningful protobuf (implemented)

| service/method | response |
| --- | --- |
| `DesktopPlatformInfo/GetPlatformInfo` | locale, platform, OS, device/installation ids, client version + int, capabilities |
| `HostsProvider/host` | dealer `wss://dealer.g2.spotify.com:443`, otherwise `spclient.wg.spotify.com:443` |
| `AccessTokenClient/getToken` | env token or empty |
| `DesktopLogin/GetSessionState` | env username or empty |

### Streams / notifications accepted and left open (no data)

`onTokenCleared`, `ProductState/SubValues`, `Prefs/Sub`,
`PubSub/addOnPushedMessageForIdent`, `PubSub/addOnNewConnectionID`,
`YourLibraryService/StreamAll`, `ConnectService/State`, `Player/GetState`,
`Player/GetError`, `Player/GetQueue`, `Scrobble/SubIncognitoMode`,
`PlaylistDataService/Subscribe`, `Watchdog/Subscribe`,
`CommonCapping/ObserveCapStateChanged`, `PlaybackService/SubPlaybackInfo`,
`PlaybackService/SubVolume`, `DesktopUpdate/SubscribeStatus`,
`DesktopAudioObserver/GetAudioOutputDevices`, `LocalFiles/SubscribeTracks`,
`Offline/SubscribeError`, `Offline/SubscribeTotalProgress`,
`DesktopNavigation/SubscribeNavigation`, `DesktopNavigation/SubscribeDeepLink`
(23 streams). Real payloads are only needed once the app is authenticated and
playback is active.

### Still empty stubs (known gaps)

`Prefs/Get`, `ProductState/GetValues`, `ProductState/PutOverridesValues`,
`DesktopRemoteConfig/GetOverrides` (x2), `GetProperties`, `GetConfiguration`,
`DesktopUpdateUi/UpdateTitlebarHeight`, `UpdateMenuState`,
`DesktopWatchdog/Subscribe`, `DesktopLifecycle/NotifyViewLoaded`,
`LocalListConfigService/Save`, `SuperConnect/CheckStudioInstalled`,
`Automix/Get*Styles*` (4), `Ads/State` (`GetState`, `PutState`).

`GetConfiguration`/`GetProperties` returning empty is visible in the console
as `TypeError: Request URL cannot be blank.` for one HTTP request that expects
an endpoint from remote config. Empty `ProductState` means the UI sees no
entitlements even with a valid token.

## 3. Playback without the original CEF host

* The bundle contains the full Spotify **harmony** player
  (`harmony-core-extension.player-router`, `core_extension_player`) including
  EME: Widevine and PlayReady key systems, MSE, license requests
  (`_extractPlayReadyChallenge`, widevine PSSH, `requestMediaKeySystemAccess`).
* Measured in the rustify window (WebView2 126):

| probe | result |
| --- | --- |
| `navigator.requestMediaKeySystemAccess` | present |
| `com.widevine.alpha` | **supported** (software L3) |
| `com.microsoft.playready` | **supported** |
| `com.microsoft.playready.recommendation.hardware` | unavailable |
| `MediaSource` | yes |

* During startup the harmony video coordinator actually initialises and probes
  PlayReady recommendations (WebView2 logs its standard PlayReady warnings).
  So the player engine runs inside our WebView2; no CEF/native audio host is
  strictly required for the web-player code path.
* Therefore playback is **not blocked by DRM availability** on this machine -
  Widevine L3 and PlayReady are available to WebView2. It is blocked by
  **session auth and licensing**:
  1. dealer transport + spclient calls need a valid access token (env bridge
     exists; issuance is the login5 blocker above),
  2. media URLs and license requests are account-scoped and go through
     Spotify's services with that token,
  3. product state (premium) comes from `ProductState`, which we stub.
* With a valid user token and matching entitlements, the bundle's own harmony
  player can in principle request a Widevine license from Spotify's license
  server and decode in WebView2. Whether Spotify accepts a token minted for a
  different client (web vs desktop client id) is untestable without a real
  account token; the dealer 401 above is the gate that decides it.

### Blocked by DRM specifically

Nothing observed blocks decoding on this host: both CDMs are exposed. What
remains proprietary is *authorization to decrypt*: Spotify's license server
requires a valid, entitled session and the client id claims issued by login5.
Without that, content keys are never delivered - this is the DRM-adjacent
part that cannot be reimplemented or bypassed.

## 4. Recommended next steps

1. With a real user-supplied token (`RUSTIFY_SPOTIFY_TOKEN`), capture the
   first dealer/spclient responses and check whether the UI leaves the error
   boundary. This single test decides how far the token bridge goes.
2. Implement `ProductState/GetValues` and `DesktopRemoteConfig` payloads from
   captured real traffic (no entitlements faked).
3. If renewal matters, add a token refresh hook (file watched or IPC command)
   so long sessions can rotate tokens; keep all credentials outside the repo.

## 5. Captured request shapes (anonymous run, 2026-12-08)

Captured through `window.__rustify_capture` in the shim (request payloads only;
responses are host-supplied and cannot be seen without a native implementation).

`ProductState/PutOverridesValues` - XPUI pushes premium UI strings before any
auth happens:

```
"ads"="0", "catalogue"="premium", "product"="premium", "type"="premium",
"name"="Spotify", "unrestricted"="1"
```

`ProductState/GetValues` and `SubValues` - empty request; the expected reply is
the account's actual product state (host-side).

`DesktopRemoteConfig/GetOverrides`, `GetProperties`, `GetConfiguration` - all
empty requests. The host is expected to return cached remote-config values
(including endpoints); our empty replies are why one request logs
`Request URL cannot be blank`.

`Prefs/Get` keys observed: `language`, `ui.miniplayer_auto_open_enabled`,
`video.subtitles`, `app.browser.zoom-level`;
`Prefs/Sub` keys: `ui.hide_hpto`, `app.browser.zoom-level`;
`DesktopUpdateUi/UpdateTitlebarHeight`: field1 = 64;
`DesktopUpdateUi/UpdateMenuState`: nested {field1, field2} enum pair.

## 6. Real-token validation procedure (safe)

The bridge reads the token only from the process environment
(`RUSTIFY_SPOTIFY_TOKEN`, optional `RUSTIFY_SPOTIFY_USERNAME`). It is printed
nowhere: startup reports only that a token is configured.

1. Put a token for your own account in the **User** environment:
   `setx RUSTIFY_SPOTIFY_TOKEN "<token>"` (new shells only; rustify reads the
   process environment).
2. Start rustify once with WebView2 remote debugging:
   `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9223`
3. After ~16 s, read state without echoing secrets:
   - `node target/calls.mjs` - Esperanto call counts,
   - `node target/state.mjs` - visible UI text and last calls,
   - `node target/pull-rpc.mjs` - ProductState/RemoteConfig requests.
4. Interpretation: dealer success is visible as the error boundary
   disappearing / no `Transport authentication failed` retries; a rejected
   token shows WebView2's `HTTP Authentication failed` on the dealer socket.

Diagnostics that print network URLs pass through `access_token=<redacted>`.
CDP debugging is opt-in per launch and never persisted.

## 7. Real-token test results (2026-12-08, user-supplied 416-char token)

Environment: token provided through `RUSTIFY_SPOTIFY_TOKEN` only; value never
printed, persisted or committed. Stable asset-server port 20518 (new default)
so WebView2's HTTP cache cannot replay CORS headers minted for a previous
origin (the first run showed exactly that: cac`Access-Control-Allow-Origin`
from port 9269 blocking origin 3932).

What changed versus the anonymous/dummy runs:
- `AccessTokenClient/getToken` calls dropped from a retry storm (11-23) to 2.
- The dealer no longer answers `HTTP Authentication failed` (dummy-token 401);
  WebView2 logs a single `net::ERR_CONNECTION_CLOSED` and the transport then
  runs as "authenticated browser transport". Whether Spotify fully accepted
  the socket cannot be proven from the shell (a direct CLI probe fails at TLS),
  but the 401 loop is gone.
- The player still shows its error boundary; the failure moved to the network
  and host layers below.

Remaining failures observed (console, WebView2 126):

| failure | detail |
| --- | --- |
| spclient preflight | `https://spclient.wg.spotify.com/gander/v2/GetUserHasUnreadNotification` - "Response to preflight request doesn't pass access control check"; related OPTIONS requests return 405 |
| spclient CORS | `https://spclient.wg.spotify.com/ads/v2/config` rejected until the fixed port removed the stale cached ACAO |
| HTTP 400 | two spclient requests rejected with 400 (context-dependent) |
| blank URL | `Request URL cannot be blank.` - DesktopRemoteConfig responses still stubs |
| event bus | `TypeError: this.send is not a function` and `UNKNOWN_OWNER` event rejections from the core coordinator/video coordinator |

Interpretation: Spotify's spclient does not allow a `http://127.0.0.1` origin
to pass a CORS preflight even though it echoes ACAO on some simple GETs. A
desktop CEF host never needs CORS because it speaks to spclient from native
code. The XPUI bundle in WebView2 uses its browser fetch transport, so the
local origin is the problem, not the token.

Next milestone recommendation: a loopback spclient proxy. Rewrite
`spclient.wg.spotify.com` fetch/XHR calls in the init script to
`http://127.0.0.1:20518/__spclient/...` and forward them server-side with the
page's own `Authorization` header (and all other headers) to the real host.
That is same-origin for the page, uses the user's own token, adds no
credentials and bypasses nothing. Only after that can the remaining 400s and
the ProductState/RemoteConfig response requirements be characterized.

## 8. M4 - why the app never got past the error boundary (fixed)

Root cause found by capturing exception stacks from the running page: the
bundle expects a **second** native binding, `window.sendCosmosRequest` /
`cancelCosmosRequest` (xpui.js module 838). Without it the video coordinator's
SUB subscription throws `this.send is not a function`, which trips the React
error boundary. Implementing the Cosmos contract (JSON request/response,
`sp://` native services, idle SUB push channels) took the app from the error
screen to the real UI: navigation, search, library, home and the player bar
render (skeleton content while unauthenticated).

Second fix: `HostsProvider/host` must return the webgate host **with** its
scheme. The bundle only strips `:443`, so a bare hostname produced the
scheme-less relative URL `POST /spclient.wg.spotify.comremote-config-resolver/
v3/unauth/configuration` against the local server (405).

Also implemented with their real protobuf shapes: `Prefs` (Get/GetAll/Sub/
SubAll/Set/Create, oneof value {number,bool,string}) and `ProductState`
(GetValues/SubValues/Put*/DelOverridesValues, key/value pairs) with persistent
stores and stream notifications.

Remaining failures are all credential-gated (dealer 401, static-token refresh,
UNKNOWN_OWNER analytics, blank-URL from a 401ed config fetch). A rustify notice
now explains an expired token instead of leaving silent skeleton loaders.

Full binding reference: `docs/HOST_CONTRACT.md`.
