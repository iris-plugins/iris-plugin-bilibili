# 哔哩哔哩插件（`community.bilibili` · Protocol 2 / ABI 2）

面向 [Iris](https://github.com/Alpenl/iris)（`v0.0.25+`）的**独立哔哩哔哩 Wasm 沙箱插件**，完全基于公开的 `iris-plugin-sdk` 构建，零主体代码侵入。

## 界面一览（v0.1.0）

- **片库海报墙**（命令面板「哔哩哔哩：打开片库」，建议快捷键 `O`）：推荐 / 热门 / 动态 / 番剧 / 直播 / 收藏 / 历史 / 搜索八个分页，带筛选胶囊、加载更多；番剧与收藏夹可点进去看选集，番剧还能「从头播放」。点海报直接起播并收起片库。
- **侧栏**：顶部输入框既能搜索，也能直接粘贴 BV 号 / 链接起播；「正在播放」卡片显示封面、标题、UP 主与分P位置，带上一P / 下一P 和刷新弹幕；下方是可折叠的分P / 选集 / 合集列表，以及账号区。
- **状态栏与工具栏**：显示分P位置与弹幕状态（点一下开关弹幕）；工具栏放片库、上一P、下一P、选集和弹幕按钮。
- **B站模式预设**（侧栏顶部的预设菜单 → 「B站模式」）：右侧常驻哔哩哔哩面板，打开首页推荐，播完自动连播。在 Iris `v0.0.26` 及以后，这个预设生效时侧栏只显示 B站面板：「文件 / 源 / 队列」标签和其他插件的面板、工具栏按钮、状态徽章都会隐藏，预设菜单、设置和应用菜单仍在；切回其他预设即恢复。更早的 Iris 会忽略这个开关，侧栏照旧。
- **登录与设置窗口**：扫码登录在独立窗口里显示二维码并自动轮询，也可粘贴 Cookie；设置窗口集中调整画质、编码、弹幕开关与透明度、账号。

## 核心特性

1. **双登录与安全凭据隔离（`secrets`）**：
   - 支持**客户端扫码登录**与**浏览器 Cookie（`SESSDATA` / `bili_jct`）导入登录**，自动完成 WBI 动态密钥刷新与参数签名；登录态加密存储于系统凭据库（macOS Keychain / Windows 凭据管理器）。
2. **七大媒体源浏览与搜索（`media_source`）**：
   - 片库与侧栏源列表内置：`首页推荐`、`热门与排行`、`关注动态`、`我的收藏`（支持收藏夹展开与夹内搜索）、`番剧与影视`、`观看历史`、`哔哩直播`。
3. **链接直达与编码/画质选流（`url_resolver`）**：
   - 支持直接打开 `bilibili.com/video/BV...`、`bangumi/play/ep...`、`live.bilibili.com/...`、`b23.tv/...` 短链，或通过命令面板输入 `BV / av / ep / 直播间号` 起播。
   - 支持 **DASH 音画分轨**（杜比视界 / 8K / 4K / 1080P60 高码率，HEVC / AV1 / AVC 编码优选与多 CDN 备用线路自动切换）以及直播 HLS 播放。
4. **弹幕、字幕与章节增强（`media_enhance` + `ui_overlay`）**：
   - 自动拉取并解压 XML 实时弹幕渲染叠加（支持右键菜单随时开关与刷新）、CC/AI 字幕自动转 WebVTT 挂载，以及视频看点章节进度条标记。

## 安装方式

1. 前往本仓库 **Releases** 页面下载最新版的 `community.bilibili.irisplugin`（附 `SHA256SUMS` 校验）。
2. 打开 **Iris → 设置 → 插件 → 安装插件包**，选择 `community.bilibili.irisplugin` 并确认权限审查即可启用。

## 本地开发与可重现打包

```bash
# 1. 运行完整离线单元测试
cargo test --locked

# 2. 编译 Wasm 并执行双次可重现校验打包
rustup target add wasm32-unknown-unknown
python3 -B package.py --locked --verify-reproducible --versioned-copy
```

构建产物输出至 `dist/community.bilibili.irisplugin` 与 `dist/SHA256SUMS`。

## 许可证

采用 `MIT OR Apache-2.0` 双重许可发布。
