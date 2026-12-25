简体中文 · [English](README.en.md)

# 哔哩哔哩插件（`community.bilibili` · Protocol 2 / ABI 2）

本项目 **0.4.0** 版（API `0.1.3`，新增侧栏视频简介与评论区）需要 **Iris v0.0.61 及以上**；Iris v0.0.43–v0.0.60 请继续使用 0.3.0 版（API `0.0.3`）。由于权限集与允许域名较 0.2.5 保持不变，已通过 GitHub 安装的用户可在 **设置 → 插件** 中一键静默原地更新，完整保留已有登录态与观看进度。

面向 [Iris](https://github.com/Alpenl/iris)（v0.0.61 或更新版本，API `0.1.3`）的**独立哔哩哔哩 Wasm 沙箱插件**，基于从 Iris `v0.0.61` 标签原样内置到 `vendor/` 的 `iris-plugin-sdk` 0.4.0 源码构建，零主体代码侵入。

## 界面一览（v0.3.x）

- **八大媒体源与多级目录**：在 Iris 侧栏「浏览」页的「位置」里选择「哔哩哔哩」，即可切换八大标签：`推荐 / 热门 / 番剧 / 课堂 / 直播 / 关注 / 收藏 / 历史`。所有目录均支持**多级面包屑导航**、**父级返回**、**目录内关键字搜索**与**文件夹一键连播**（`playable_folder`）。按 BV / av / ep / 课堂链接 / 合集或空间链接直达播放可用命令「哔哩哔哩：输入 BV / av / ep / 直播间号播放…」（建议按键 `u`）。关注、收藏、历史需要登录，未登录时在标签页内直接提供登录入口。
- **合集、系列、订阅合集与 UP 主空间**：
  - 完整支持稿件多章节合集（`章节 → 剧集 → 多 P 分集` 三级展开与扁平化连播队列）、UP 主视频系列（Series）、收藏页内联展示的**稍后再看**与**订阅合集 / 订阅收藏夹**。
  - 搜索支持切换 `UP主`（`bili_user`）、`课堂`、`番剧`、`影视`、`直播` 类型；点进任意 UP 主空间可浏览投稿动态、合集与系列列表以及 UP 主课堂。
  - 列表条目提供快捷行内操作（`打开所属目录`、`查看合集`、`查看分P`、`UP主空间`、`复制B站链接`），播放中也可通过右键菜单或命令面板执行「哔哩哔哩：打开当前条目所属目录」一键回到当前视频所在的合集、番剧、课程或分 P 目录。
- **B站课堂（Cheese / PUGV）**：
  - 独立 `课堂` 标签支持精选推荐、热门榜单、全部分类浏览、课堂搜索（`seasonSeek`），以及登录后的**已购课程**与**收藏课程**。
  - 自动适配分章节课程大纲与目录分段（`ep_catalogue`）两种课程结构，支持 DASH 高清音画分轨与 5 分钟免费试看流（`is_preview`），并打通课堂专属 XML 弹幕、CC/AI 字幕与章节看点、本机断点续播及 `type=10` 云端学习进度心跳上报。
- **播放列表与选集**：分 P、合集、系列、番剧剧集与课堂课时均列在 Iris「播放列表」页的「接下来」中（超长列表自动按当前播放位置滑动窗口）；标题下方与右键菜单提供「弹幕 开/关」「刷新弹幕」「打开当前条目所属目录」。
- **设置**：插件面板聚焦账号与偏好设置——登录状态与切换 / 退出账号、最高画质、首选编码、弹幕开关与不透明度、本机观看记录。从浏览页右上角的齿轮进入。
- **启播加速与断点续播**：
  - 列表页预缓存 `bvid → cid`，WBI 就绪时 `/view` 与 `/playurl` 双请求并行；DASH 仅保留最佳 AAC（加可选 FLAC / 杜比）减少宿主串行音轨探测；`view_cache` / `season_cache` / `cheese_cache` 加速切集与切画质。
  - 自动持久化本机观看进度，重开自动从上次位置续播，登录后同时合并云端历史（含普通稿件、番剧与课堂）并定时上报心跳进度。
- **状态栏与工具栏**：显示当前分 P / 剧集 / 课时位置（点击跳转到播放列表选集）与弹幕状态（点击开关弹幕）；工具栏保留「浏览」入口。上一 P / 下一 P 在命令面板中提供，也可在 Iris 快捷键设置中绑键（建议 `q` / `w`）。
- **B站模式预设**（工作区预设菜单 → 「B站模式」）：侧栏专注展示哔哩哔哩，打开首页推荐并开启播完自动连播；切回其他预设即可恢复。

## 核心特性

1. **双登录与安全凭据隔离（`secrets`）**：
   - 支持**客户端扫码登录**与**浏览器 Cookie（`SESSDATA` / `bili_jct`）导入登录**，自动完成 WBI 动态密钥刷新与参数签名；登录态加密存储于系统凭据库（macOS Keychain / Windows 凭据管理器）。
2. **八大媒体源、多级目录与合集体系（`media_source`）**：
   - 内置：`推荐`、`热门`（含排行榜与入站必刷）、`番剧`（追番、索引、正片/PV 章节与关联季度）、`课堂`（精选、热门榜、分类、已购与收藏课程）、`直播`、`关注`（含视频、番剧与合集动态）、`收藏`（内联稍后再看、创建的收藏夹、订阅合集与订阅收藏夹）、`历史`（云端观看历史，支持课堂/番剧/稿件续播）。
3. **全场景链接直达与编码/画质选流（`url_resolver`）**：
   - 支持直接打开 `bilibili.com/video/BV...`、`bangumi/play/ep...|ss...`、`cheese/play/ss...|ep...`、`medialist/play/...`（稍后再看、收藏夹、合集、系列）、`bilibili.com/list/...`、`space.bilibili.com/...`（UP 主空间、合集与系列、课堂）、`live.bilibili.com/...`、`b23.tv/...` 短链，或直接输入 `BV / av / ep / ss / 直播间号` 起播。
   - 支持 **DASH 音画分轨**（杜比视界 / 8K / 4K / 1080P60 高码率，HEVC / AV1 / AVC 编码优选与 HTTPS CDN 优先）、课堂试看 MP4 以及 FLV / HLS 直播。直播优先选择 HTTPS 与连续传输的 FLV，并可在播放时手动切换 HLS fMP4 或 TS 线路。
4. **弹幕、字幕与章节增强（`media_enhance` + `ui_overlay`）**：
   - 自动拉取并解压 XML 实时弹幕渲染叠加（支持随时开关与刷新）、CC/AI 字幕自动转 WebVTT 挂载，以及视频与课堂章节看点进度条标记。

## 安装方式

### 方式一：在 Iris 内通过 GitHub 仓库安装（推荐）
1. 打开 **Iris → 设置 → 插件 → 发现 → 手动安装 → GitHub 仓库…**。
2. 输入 `iris-plugins/iris-plugin-bilibili`，Iris 会自动校验 Release 的 `SHA256SUMS` 并弹出权限审阅确认安装。

### 方式二：手动下载 `.irisplugin` 安装
1. 前往本仓库 **Releases** 页面下载最新版的 `community.bilibili.irisplugin`（附 `SHA256SUMS` 校验）。
2. 打开 **Iris → 设置 → 插件 → 发现 → 手动安装 → 本地安装包…**，选择安装包并确认权限审查即可启用。

## 本地开发与可重现打包

```bash
# 1. 校验插件清单并运行完整离线单元测试
python3 -B package.py --manifest-only-check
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
