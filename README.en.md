[简体中文](README.md) · English

# Bilibili Plugin (`community.bilibili` · Protocol 2 / ABI 2)

For Iris v0.0.43 and later, including v0.0.59, use release 0.2.8 (API `0.0.3`). If already installed from GitHub, check for updates in Settings → Plugins to keep your existing data.

A standalone **Bilibili Wasm sandbox plugin** for [Iris](https://github.com/Alpenl/iris) (`v0.0.43` or later, Plugin API `0.0.3`), built on the public `iris-plugin-sdk` with zero changes to Iris core.

## Overview (`v0.2.x`)

- **Browse**: Select **哔哩哔哩** under `Browse → Locations` to switch across seven tabs: `Recommend / Popular / Bangumi / Live / Following / Favorites / History`, with search at the top. Use command **哔哩哔哩：输入 BV / av / ep / 直播间号播放…** (suggested shortcut `u`) to jump directly by ID. Tabs requiring sign-in display an inline login prompt when signed out.
- **Playlist**: Multi-part (`分P`) videos and bangumi episodes appear in Iris's `Playlist` page under `Up Next`; plugin action buttons (**Danmaku On/Off**, **Reload Danmaku**) appear under the title and in the context menu.
- **Settings Panel**: Focused purely on account and preferences (account status, sign-in/switch/sign-out, max quality, preferred codec, danmaku toggle, opacity, display area (top quarter, half, three quarters, or full screen), density, scroll speed (50%–150%), and local watch history), reachable via the gear icon in the `Browse` header. Danmaku avoids occupied rows and skips excess cues when all rows are busy. Density is a sampling cap.
- **Fast Startup & Resume**:
  - Pre-caches `bvid → cid` from listing pages, runs `/view` and `/playurl` concurrently once WBI keys are ready, keeps the best AAC stream (plus optional FLAC/Dolby) to minimize serial audio probes, and caches view/season metadata for quick part switching.
  - Persists local watch progress automatically, merges cloud history when signed in, and reports playback heartbeat progress.
- **Status Bar & Toolbar**: Displays part position (click to pick a part in the Playlist), danmaku state (click to toggle), and danmaku display area (click to cycle quarter, half, three quarters, and full screen); the toolbar holds only Browse. Prev/Next Part are in the command palette and can be bound to keys in Iris shortcut settings (suggested `q` / `w`).
- **Bilibili Mode Preset**: Available from the workspace preset menu — locks the sidebar to Bilibili, opens Recommendations, and enables auto-next playback.

## Features

1. **Dual Sign-In & OS Credential Vault (`secrets`)**:
   - Supports **QR code sign-in** (auto-polling modal) and **browser Cookie (`SESSDATA` / `bili_jct`) import**, with automatic WBI key refresh and request signing. Credentials are stored encrypted in macOS Keychain / Windows Credential Manager.
2. **Seven Media Sources & Search (`media_source`)**:
   - `Recommend`, `Popular` (including rankings), `Bangumi` (following & index), `Live`, `Following` (feed), `Favorites` (folder browsing & in-folder search), and `History` (cloud watch history).
3. **Direct URL Resolution & Quality/Codec Selection (`url_resolver`)**:
   - Opens `bilibili.com/video/BV...`, `bangumi/play/ep...`, `live.bilibili.com/...`, `b23.tv/...` short links, or raw `BV / av / ep / room` IDs directly.
   - Supports **DASH adaptive audio/video** (Dolby Vision / 8K / 4K / 1080P60, HEVC / AV1 / AVC preference, HTTPS CDN priority) and live FLV and HLS streams. Live playback prefers HTTPS and uses continuous FLV on comparable CDNs to reduce buffering from short segments. You can select HLS fMP4 or TS manually when the room offers them.
4. **Danmaku, Subtitles & Chapters (`media_enhance` + `ui_overlay`)**:
   - Fetches and decompresses real-time XML danmaku overlays, converts CC/AI subtitles to WebVTT, and attaches chapter markers to the timeline.

## Permissions

| Permission | Purpose |
| --- | --- |
| `read_state` | Observe active playback state and position for resume, heartbeat reporting, and danmaku sync. |
| `media_source` | Provide the seven Bilibili tabs, search, folder expansion, and DASH/FLV/HLS resolution. |
| `url_resolver` | Handle `bilibili.com` and `b23.tv` URLs opened directly in Iris. |
| `media_enhance` | Attach CC/AI WebVTT subtitles and chapter markers. |
| `secrets` | Store Bilibili cookies/session credentials securely in the OS vault. |
| `notifications` | Display sign-in, sync, and playback feedback. |
| `ui_sidebar` | Render the Account & Settings panel. |
| `ui_status` | Show part progress and clickable danmaku status badge. |
| `ui_toolbar` | Provide the Browse button. |
| `ui_overlay` | Render scrolling timed danmaku over the video viewport. |
| `ui_modal` | Show QR sign-in, Cookie import, direct ID open, and Settings dialogs. |
| `net_http` | Communicate with Bilibili API and CDN hosts declared in `plugin.json`. |

## Installation

### Option 1: Install from GitHub inside Iris (Recommended)
1. Open **Iris → Settings → Plugins → Discover → Manual Install → GitHub Repository…**.
2. Enter `iris-plugins/iris-plugin-bilibili`. Iris verifies `SHA256SUMS` from Releases and opens the permission review prompt.

### Option 2: Manual `.irisplugin` Install
1. Download the latest `community.bilibili.irisplugin` (and `SHA256SUMS`) from **Releases**.
2. Open **Iris → Settings → Plugins → Discover → Manual Install → Local Package…**, select the archive, and confirm permissions.

## Compatibility & Verified Platforms

- **Iris v0.0.43 or later** · Protocol 2 / ABI 2 · API `0.0.3`.
- **Verified platforms**: Offline unit tests (`cargo test --locked`), Clippy (native + `wasm32-unknown-unknown`), and reproducible Wasm packaging verified on macOS, Windows, and Linux CI (`ubuntu-24.04`).

## Local Development & Reproducible Packaging

```bash
# 1. Run offline unit tests and manifest validation
python3 -B package.py --manifest-only-check
cargo test --locked

# 2. Build Wasm and verify reproducible double-build packaging
rustup target add wasm32-unknown-unknown
python3 -B package.py --locked --verify-reproducible --versioned-copy
```

Build outputs are written to `dist/community.bilibili.irisplugin`, `dist/community.bilibili-v<version>.irisplugin`, and `dist/SHA256SUMS`.

## Contributing

This plugin is currently maintained by a single maintainer and is [looking for co-maintainers](https://github.com/iris-plugins/iris-plugin-bilibili/issues/4). Bug fixes, upstream API updates, and community support are all welcome. Start with [`good first issue`](https://github.com/iris-plugins/iris-plugin-bilibili/labels/good%20first%20issue) and see the [Contributing Guide](https://github.com/iris-plugins/.github/blob/main/CONTRIBUTING.md).

## License

Dual-licensed under `MIT OR Apache-2.0`.
