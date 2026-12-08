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

## M1 - repository scaffold and static server (in progress)

Done:
- new repository at `G:\rustify`, assets copied to gitignored `assets/`
- asset sync scripts (PowerShell + bash)
- `src/server.rs`: byte-faithful static serving, SPA fallback, path-traversal
  rejection, MIME map, ETag/304, single-range HTTP requests, HEAD support
- `tests/serve.rs`: sha256 fidelity for index/xpui.js/helpers/fonts/locales,
  SPA fallback vs 404, traversal rejection, 304 revalidation, range requests
- `src/main.rs`: CLI (`--root`, `RUSTIFY_ASSET_ROOT`)

Blocked: no C++ linker on the machine. Installing VS 2022 Build Tools (MSVC
workload); rustup 1.100 (MSVC target) already installed.

Next: run `cargo test` once the linker is available, then commit M1.
