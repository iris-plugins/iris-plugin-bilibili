简体中文 · [English](README.en.md)

# 哔哩哔哩插件（`community.bilibili` · Protocol 2 / ABI 2）

Iris v0.0.43 及之后的版本（包括 v0.0.59）都用本项目 0.2.8 版（API `0.0.3`）。已通过 GitHub 安装的用户可在设置 → 插件中检查更新，原地升级保留已有数据。

面向 [Iris](https://github.com/Alpenl/iris)（v0.0.43 或更新版本，API `0.0.3`）的**独立哔哩哔哩 Wasm 沙箱插件**，完全基于公开的 `iris-plugin-sdk` 构建，零主体代码侵入。

## 界面一览（v0.2.x）

- **浏览**：在 Iris 侧栏「浏览」页的「位置」里点「哔哩哔哩」，内容是一排标签：`推荐 / 热门 / 番剧 / 直播 / 关注 / 收藏 / 历史`。搜索框在标签上方。按 BV / av / ep / 直播间号直达播放用命令「哔哩哔哩：输入 BV / av / ep / 直播间号播放…」（建议按键 `u`）。关注、收藏、历史需要登录，没登录时在标签里原地给登录入口。
- **播放列表**：分P、番剧剧集由 Iris 列在「播放列表」页的「接下来」里；标题下面的按钮行是插件提供的「弹幕 开/关」「刷新弹幕」（也在右键菜单里）。
- **设置**：插件面板只放账号和设置——登录状态与切换 / 退出账号、最高画质、首选编码、弹幕开关、不透明度、显示区域（上方 1/4、1/2、3/4 或全屏）、弹幕密度与滚动弹幕速度（50%–150%）、本机观看记录。弹幕会避开正在显示的同一行内容，行数不足时跳过超出的弹幕；密度表示采样上限。从浏览页右上角的齿轮进入。
- **启播加速与断点续播**：
  - 列表页预缓存 `bvid → cid`，WBI 就绪时 `/view` 与 `/playurl` 双请求并行；DASH 仅保留最佳 AAC（加可选 FLAC / 杜比）减少宿主串行音轨探测；`view_cache` / `season_cache` 加速切 P 与回看。
  - 自动持久化本机观看进度，重开自动从上次位置续播，登录后同时合并云端历史并定时上报心跳进度。
- **状态栏与工具栏**：显示分P位置（点一下到播放列表选集）、弹幕状态（点一下开关弹幕）与弹幕显示区域（点一下循环切换 1/4、1/2、3/4 和全屏）；工具栏只放「浏览」。上一P / 下一P 在命令面板里，也可以在 Iris 的快捷键设置里绑键（建议 `q` / `w`）。
- **B站模式预设**（工作区预设菜单 → 「B站模式」）：侧栏只显示哔哩哔哩，打开推荐，播完自动连播。切回其他预设即恢复。
- **登录与设置窗口**：扫码登录在独立窗口里显示二维码并自动轮询，也可粘贴 Cookie；设置窗口集中调整画质、编码、弹幕开关、不透明度、显示区域、密度、滚动弹幕速度与账号。

## 核心特性

1. **双登录与安全凭据隔离（`secrets`）**：
   - 支持**客户端扫码登录**与**浏览器 Cookie（`SESSDATA` / `bili_jct`）导入登录**，自动完成 WBI 动态密钥刷新与参数签名；登录态加密存储于系统凭据库（macOS Keychain / Windows 凭据管理器）。
2. **七大媒体源浏览与搜索（`media_source`）**：
   - 内置：`推荐`、`热门`（含排行榜）、`番剧`（含追番与索引）、`直播`、`关注`（关注动态）、`收藏`（支持收藏夹展开与夹内搜索）、`历史`（云端观看历史）。
3. **链接直达与编码/画质选流（`url_resolver`）**：
   - 支持直接打开 `bilibili.com/video/BV...`、`bangumi/play/ep...`、`live.bilibili.com/...`、`b23.tv/...` 短链，或输入 `BV / av / ep / 直播间号` 起播。
   - 支持 **DASH 音画分轨**（杜比视界 / 8K / 4K / 1080P60 高码率，HEVC / AV1 / AVC 编码优选与 HTTPS CDN 优先）以及 FLV 和 HLS 直播。直播优先选择 HTTPS，同等 CDN 条件下优先使用连续传输的 FLV，减少短分片带来的缓冲。可在播放时手动切换到房间提供的 HLS fMP4 或 TS 线路。
4. **弹幕、字幕与章节增强（`media_enhance` + `ui_overlay`）**：
   - 自动拉取并解压 XML 实时弹幕渲染叠加（支持右键菜单随时开关与刷新）、CC/AI 字幕自动转 WebVTT 挂载，以及视频看点章节进度条标记。

## 安装方式

### 方式一：在 Iris 内通过 GitHub 仓库安装（推荐）
1. 打开 **Iris → 设置 → 插件 → 发现 → 手动安装 → GitHub 仓库…**。
2. 输入 `iris-plugins/iris-plugin-bilibili`，Iris 会自动校验 Release 的 `SHA256SUMS` 并弹出权限审阅确认安装。

### 方式二：手动下载 `.irisplugin` 安装
1. 前往本仓库 **Releases** 页面下载最新版的 `community.bilibili.irisplugin`（附 `SHA256SUMS` 校验）。
2. 打开 **Iris → 设置 → 插件 → 发现 → 手动安装 → 本地安装包…**，选择安装包并确认权限审查即可启用。

## 本地开发与可重现打包

```bash
# 1. 运行完整离线单元测试
cargo test --locked

# 2. 编译 Wasm 并执行双次可重现校验打包
rustup target add wasm32-unknown-unknown
python3 -B package.py --locked --verify-reproducible --versioned-copy
```

构建产物输出至 `dist/community.bilibili.irisplugin`、`dist/community.bilibili-v<version>.irisplugin` 与 `dist/SHA256SUMS`。

## 参与维护

这个插件目前只有一位维护者，正在[招募共同维护者](https://github.com/iris-plugins/iris-plugin-bilibili/issues/4)。修 bug、跟进上游接口变化、回答使用问题都欢迎，入门可以从带 [`good first issue`](https://github.com/iris-plugins/iris-plugin-bilibili/labels/good%20first%20issue) 的 Issue 开始，贡献流程见 [贡献指南](https://github.com/iris-plugins/.github/blob/main/CONTRIBUTING.md)。

## 许可证

采用 `MIT OR Apache-2.0` 双重许可发布。
