# 哔哩哔哩插件（`community.bilibili` · Protocol 2 / ABI 2）

面向 [Iris](https://github.com/Alpenl/iris)（`v0.0.25+`）的**独立哔哩哔哩 Wasm 沙箱插件**，完全基于公开的 `iris-plugin-sdk` 构建，零主体代码侵入。

## 界面一览（v0.1.0）

- **三页一体化侧栏**（顶部导航 `在看 / 发现 / 我的 / 设置`，零大弹窗打断）：
  - **在看**：顶部输入框既能搜索，也能直接粘贴 BV 号 / 链接直达播放；空闲时自动加载 2 列 16:9 首页推荐视频与「继续观看」记录；播放时显示封面卡（上一P / 下一P / 弹幕开关 / 刷新弹幕）及展开的分P / 选集 / 合集列表。
  - **发现**：推荐 / 热门 / 番剧 / 直播四大分区与内联搜索结果，带紧凑筛选胶囊与加载更多；番剧 3 列竖图支持点进去选集或「从头播放」，点击任意视频封面直接起播并切回「在看」。
  - **我的**：默认直接展示「本机观看记录」（带时间戳与断点续播），并支持切换关注动态、收藏夹与云端历史。
- **启播加速与断点续播**：
  - 列表页预缓存 `bvid → cid`，WBI 就绪时 `/view` 与 `/playurl` 双请求并行；DASH 仅保留最佳 AAC（加可选 FLAC / 杜比）减少宿主串行音轨探测；`view_cache` / `season_cache` 加速切 P 与回看。
  - 自动持久化本机观看进度，重开自动从上次位置续播，登录后同时合并云端历史并定时上报心跳进度。
- **状态栏与工具栏**：显示分P位置与弹幕状态（点一下开关弹幕）；工具栏提供发现、上一P、下一P、选集和弹幕按钮。
- **B站模式预设**（侧栏顶部的预设菜单 → 「B站模式」）：右侧常驻哔哩哔哩面板，自动加载推荐视频，播完自动连播。在 Iris `v0.0.26+` 生效时独占侧栏，切回其他预设即恢复。
- **登录与设置窗口**：扫码登录在独立窗口里显示二维码并自动轮询，也可粘贴 Cookie；设置窗口集中调整画质、编码、弹幕开关与透明度、账号。

## 核心特性

1. **双登录与安全凭据隔离（`secrets`）**：
   - 支持**客户端扫码登录**与**浏览器 Cookie（`SESSDATA` / `bili_jct`）导入登录**，自动完成 WBI 动态密钥刷新与参数签名；登录态加密存储于系统凭据库（macOS Keychain / Windows 凭据管理器）。
2. **七大媒体源浏览与搜索（`media_source`）**：
   - 内置：`首页推荐`、`热门与排行`、`关注动态`、`我的收藏`（支持收藏夹展开与夹内搜索）、`番剧与影视`、`观看历史`、`哔哩直播`。
3. **链接直达与编码/画质选流（`url_resolver`）**：
   - 支持直接打开 `bilibili.com/video/BV...`、`bangumi/play/ep...`、`live.bilibili.com/...`、`b23.tv/...` 短链，或输入 `BV / av / ep / 直播间号` 起播。
   - 支持 **DASH 音画分轨**（杜比视界 / 8K / 4K / 1080P60 高码率，HEVC / AV1 / AVC 编码优选与 HTTPS CDN 优先）以及直播 HLS 播放。
4. **弹幕、字幕与章节增强（`media_enhance` + `ui_overlay`）**：
   - 自动拉取并解压 XML 实时弹幕渲染叠加（支持右键菜单随时开关与刷新）、CC/AI 字幕自动转 WebVTT 挂载，以及视频看点章节进度条标记。

## 安装方式

### 方式一：在 Iris 内通过 GitHub 仓库安装（推荐）
1. 打开 **Iris → 设置 → 插件 → 发现 → 手动安装 → GitHub 仓库…**。
2. 输入 `iris-plugins/iris-plugin-bilibili`，Iris 会自动校验 Release 的 `SHA256SUMS` 并弹出权限审阅确认安装。

### 方式二：手动下载 `.irisplugin` 安装
1. 前往本仓库 **Releases** 页面下载最新版的 `community.bilibili.irisplugin`（附 `SHA256SUMS` 校验）。
2. 打开 **Iris → 设置 → 插件 → 安装插件包**，选择安装包并确认权限审查即可启用。

## 本地开发与可重现打包

```bash
# 1. 运行完整离线单元测试
cargo test --locked

# 2. 编译 Wasm 并执行双次可重现校验打包
rustup target add wasm32-unknown-unknown
python3 -B package.py --locked --verify-reproducible --versioned-copy
```

构建产物输出至 `dist/community.bilibili.irisplugin`、`dist/community.bilibili-v0.1.0.irisplugin` 与 `dist/SHA256SUMS`。

## 许可证

采用 `MIT OR Apache-2.0` 双重许可发布。
