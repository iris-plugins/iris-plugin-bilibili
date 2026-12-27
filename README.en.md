[简体中文](README.md) · English

# Bilibili Plugin (`community.bilibili` · Protocol 2 / ABI 2)

Release **0.4.2** (Plugin API `0.1.3`, sidebar 简介/评论 content panel) requires **Iris v0.0.61 or later**; on Iris v0.0.43–v0.0.60 keep using **[0.2.5](https://github.com/iris-plugins/iris-plugin-bilibili/releases/tag/v0.2.5)** (Plugin API `0.0.3`). Because permissions and allowed network hosts are unchanged from `0.2.5`, existing GitHub installations update silently in place via **Settings → Plugins** while preserving credentials and watch progress.

A standalone **Bilibili Wasm sandbox plugin** for [Iris](https://github.com/Alpenl/iris) (`v0.0.61` or later, Plugin API `0.1.3`), built on the `iris-plugin-sdk` 0.4.0 sources vendored from the Iris `v0.0.61` tag (`vendor/`) with zero changes to Iris core.

In Iris v0.0.62 and later, enable **Settings → Appearance → Timeline Curve**. Each on-demand part or episode uses native Bilibili activity when available, otherwise the density of the downloaded comments by playback time. Hiding the overlay does not disable the curve. Live streams and videos without either signal keep the plain timeline.

## Overview (`v0.4.x`)

- **Eight Sources & Multi-Level Directories**: Select **哔哩哔哩** under `Browse → Locations` to switch across eight tabs: `Recommend / Popular / Bangumi / Cheese / Live / Following / Favorites / History`. Every folder supports **clickable multi-level breadcrumbs**, **parent navigation**, **in-folder keyword filtering**, and **one-click playable folders** (`playable_folder`). Use command **哔哩哔哩：输入 BV / av / ep / 直播间号播放…** (suggested shortcut `u`) to jump directly by ID or URL. Tabs requiring sign-in display an inline login prompt when signed out.
- **Collections, Series, Subscribed Favorites & Creator Spaces**:
  - Full 3-level UGC collection browsing (`Sections → Episodes → Multi-P Parts`) with flattened continuous playlists, UP video series, and inline **Watchlater (`稍后再看`)** plus **Subscribed Collections & Folders** directly on the `Favorites` root page.
  - Search supports filtering by **Creators (`bili_user`)**, **Cheese Courses**, **Bangumi**, **Movies/TV**, and **Live Rooms**; drill into any creator space to browse uploads, collections & series, and Cheese courses.
  - Listing cards expose inline quick actions (**Open Parent Directory**, **View Collection**, **View Parts**, **Creator Space**, **Copy Bilibili Link**), and the context-menu / command-palette action **哔哩哔哩：打开当前条目所属目录** (`open_directory`) jumps straight from the active player item back to its parent collection, bangumi season, course, or multi-part directory.
- **Bilibili Cheese / Courses (`课堂` / PUGV)**:
  - Dedicated `Cheese` tab covering featured courses, hot rankings, category drill-down, `seasonSeek` course search, and signed-in **Purchased Courses** & **Favorited Courses**.
  - Supports both sectioned course outlines and `ep_catalogue` lesson-range outlines, DASH adaptive playback plus 5-minute MP4 trial previews (`is_preview`), real-time XML danmaku, `aid`-signed WBI CC/AI subtitles & timeline chapters, local watch resume, and `type=10` cloud progress heartbeats.
- **Playlist**: Multi-part (`分P`) videos, UGC collections, series, bangumi episodes, and Cheese lessons populate Iris's `Playlist` page under `Up Next` (with automatic sliding windows for large series); plugin action buttons (**Danmaku On/Off**, **Reload Danmaku**, **Open Directory**, **Video Intro**) appear under the title and in the context menu.
- **Comments, Intro and Settings**
  - During video, Bangumi or Cheese playback, open **Plugin Settings** in the Browse header. Comments open first. Select **简介** (Intro) or **设置** (Settings) to scroll each page independently. Returning to comments reloads the list and keeps the sort order and reply target.
    - **Rich Intro (`简介`)**: Expandable `RichText` showing title, uploader/co-creators, stats, tags, `desc_v2` `@mentions` & links, Bangumi ratings/actors/staff, and Cheese release info/FAQ/brief images. Also reachable anytime from the right-click context menu or command palette via **哔哩哔哩：视频简介** (`intro`) in a dedicated modal.
    - **Paginated Comments & Sub-Replies (`评论` / `楼中楼`)**: **Hot / Latest** sort switching, cursor pagination (UGC/Bangumi `type=1`, Cheese `type=33` keyed by `ep_id`; anonymous reads omit `buvid3` while sending `CURRENT_FNVAL=4048` for full 20/page pagination, with a sign-in hint row at the end), pinned & uploader-liked badges, inline comment pictures, and thread **Expand / Load More / Collapse**.
    - **Likes & Multiline Comment / Reply Posting**: Signed-in users can like comments, target any comment or sub-reply, and post via the sidebar `TextArea` editor. *(Note: write success response parsing is coded defensively and verified structurally offline; live write verification requires an authenticated user account.)*
- **Settings Panel**: Account status, sign-in/switch/sign-out, max quality, preferred codec, danmaku toggle, opacity, display area, density and scroll speed (50%–150%), and local watch history — reachable via the gear icon in the `Browse` header (select **设置** during playback).
- **Fast Startup & Resume**:
  - Pre-caches `bvid → cid` from listing pages, runs `/view` and `/playurl` concurrently once WBI keys are ready, keeps the best AAC stream (plus optional FLAC/Dolby) to minimize serial audio probes, and caches view/season/cheese metadata for instant episode and quality switching.
  - Persists local watch progress automatically, merges cloud history (across UGC, Bangumi, and Cheese) when signed in, and reports playback heartbeat progress.
- **Status Bar & Toolbar**: Displays part/episode/lesson position (click to pick an item in the Playlist) and danmaku state (click to toggle); the toolbar holds only Browse. Prev/Next Part are in the command palette and can be bound to keys in Iris shortcut settings (suggested `q` / `w`).
- **Bilibili Mode Preset**: Available from the workspace preset menu — locks the sidebar to Bilibili, opens Recommendations, and enables auto-next playback.

## Features

1. **Dual Sign-In & OS Credential Vault (`secrets`)**:
   - Supports **QR code sign-in** (auto-polling modal) and **browser Cookie (`SESSDATA` / `bili_jct`) import**, with automatic WBI key refresh and request signing. Credentials are stored encrypted in macOS Keychain / Windows Credential Manager.
2. **Eight Media Sources, Multi-Level Directories & Collections (`media_source`)**:
   - `Recommend`, `Popular` (including rankings & must-watch), `Bangumi` (following, index, main/PV sections & related seasons), `Cheese` (featured, hot rankings, categories, purchased & favorited courses), `Live`, `Following` (video, bangumi & collection feed), `Favorites` (inline Watchlater, created folders, subscribed collections & subscribed folders), and `History` (cloud watch history across UGC, Bangumi & Cheese).
3. **Comprehensive URL Resolution & Quality/Codec Selection (`url_resolver`)**:
   - Opens `bilibili.com/video/BV...`, `bangumi/play/ep...|ss...`, `cheese/play/ss...|ep...`, `medialist/play/...` (Watchlater, favorites, collections, series), `bilibili.com/list/...`, `space.bilibili.com/...` (creator spaces, collections/series, courses), `live.bilibili.com/...`, `b23.tv/...` short links, or raw `BV / av / ep / ss / room` IDs directly.
   - Supports **DASH adaptive audio/video** (Dolby Vision / 8K / 4K / 1080P60, HEVC / AV1 / AVC preference, HTTPS CDN priority), Cheese MP4 trial previews, and live FLV and HLS streams. Live playback prefers HTTPS and continuous FLV on comparable CDNs, with manual switching to HLS fMP4 or TS when offered.
4. **Danmaku, Subtitles & Chapters (`media_enhance` + `ui_overlay`)**:
   - Fetches and decompresses real-time XML danmaku overlays, converts CC/AI subtitles to WebVTT, and attaches chapter markers to the timeline for both regular videos and Cheese courses.
5. **Sidebar Intro & Interactive Comments (API `0.1.3` Content Panel, Zero New Permissions)**:
   - Reuses existing `ui_sidebar`, `ui_modal`, and `net_http` permissions with Iris content widgets (`RichText` + `Collection` + `TextArea`) for rich video/Bangumi/Cheese intros, paginated comments & sub-replies, likes, and multiline comment posting — adding no permissions or network hosts so upgrades remain silent.

## Permissions

| Permission | Purpose |
| --- | --- |
| `read_state` | Observe active playback state and position for resume, heartbeat reporting, and danmaku sync. |
| `media_source` | Provide the eight Bilibili tabs, search, hierarchical directories, collections, Cheese courses, and DASH/FLV/HLS resolution. |
| `url_resolver` | Handle `bilibili.com` (video, bangumi, cheese, medialist, list, space, live) and `b23.tv` URLs opened directly in Iris. |
| `media_enhance` | Attach CC/AI WebVTT subtitles and chapter markers. |
| `secrets` | Store Bilibili cookies/session credentials securely in the OS vault. |
| `notifications` | Display sign-in, sync, and playback feedback. |
| `ui_sidebar` | Show separate Comments, Intro and Settings pages. |
| `ui_status` | Show part/episode/lesson progress and clickable danmaku status badge. |
| `ui_toolbar` | Provide the Browse button. |
| `ui_overlay` | Render scrolling timed danmaku over the video viewport. |
| `ui_modal` | Show QR sign-in, Cookie import, direct ID open, full Video Intro, and Settings dialogs. |
| `net_http` | Communicate with Bilibili API and CDN hosts declared in `plugin.json`. |

## Installation

### Option 1: Install from GitHub inside Iris (Recommended)
1. Open **Iris → Settings → Plugins → Discover → Manual Install → GitHub Repository…**.
2. Enter `iris-plugins/iris-plugin-bilibili`. Iris verifies `SHA256SUMS` from Releases and opens the permission review prompt.

### Option 2: Manual `.irisplugin` Install
1. Download the latest `community.bilibili.irisplugin` (and `SHA256SUMS`) from **Releases**.
2. Open **Iris → Settings → Plugins → Discover → Manual Install → Local Package…**, select the archive, and confirm permissions.

## Compatibility & Verified Platforms

- **Iris v0.0.61 or later** · Protocol 2 / ABI 2 · API `0.1.3`.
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
