# Rust Finder（原 Explorer.rs）— 基于 Rust + GPUI 的 macOS 文件管理器 · 工作计划

> 目标：做一个界面干净清爽、操作便捷人性的 macOS 文件管理器，定位类似 Windows Explorer。
> 本文档是唯一的进度看板：每完成一项，把 `[ ]` 改成 `[x]`。

---

## 0. 环境准备（半天）

- [x] 安装 Rust 工具链：`curl https://sh.rustup.rs -sSf | sh`（stable, aarch64-apple-darwin），已装 1.100.0；非交互 shell 需 `export PATH="$HOME/.cargo/bin:$PATH"`
- [x] 确认 Xcode Command Line Tools（已存在：`/Library/Developer/CommandLineTools`）
- [x] 验证：`cargo new hello && cargo run`（以 core 单测通过代替）
- [x] 阅读 GPUI 官方文档（zed.dev/gpui）与 Zed 仓库中 `crates/gpui` 的示例，确认当前 API 版本（GPUI 仍在快速演进，API 变动频繁，必须锁定一个 commit）

**技术决策：GPUI 引入方式**
- 优先：`gpui = { git = "https://github.com/zed-industries/zed", rev = "<锁定的 commit>" }`
- 备选：crates.io 上的 `gpui` 发布版本（若版本足够新）
- 原因：GPUI 只有 git 依赖才是最新 API，锁定 rev 避免构建突然坏掉
- **已定**：`rev = b47d928`（2026-11-27），crates.io 的 0.2.2 已是一年前版本，不用
- **本机环境结论**
  - 本机只有 Command Line Tools，没有完整 Xcode，默认构建会因 `xcrun metal` 失败 → `gpui_platform` 开 `runtime_shaders` feature（运行时编译 shader）绕过
  - `gpui_platform` 只开 `font-kit`（macOS 渲染必需），wayland/x11 不需要
  - 沙箱不允许写 `~/.cargo`，构建统一用 `CARGO_HOME=$PWD/.cargo-home`（已 gitignore）；每次构建前 `export PATH="$HOME/.cargo/bin:$PATH" CARGO_HOME="$PWD/.cargo-home"`

---

## 1. 产品设计（1 天，在写代码前定稿）

### 1.1 设计原则
1. **干净清爽**：大量留白、统一的 8px 栅格、SF Pro 字体、半透明侧栏（macOS 原生 `NSVisualEffectView` 风格）、克制的强调色
2. **操作便捷**：所有高频操作有快捷键；鼠标和键盘都不需要切换模式
3. **人性化**：操作有即时反馈（hover/选中/过渡动画）、危险操作有确认、支持撤销（删除先进废纸篓）

### 1.2 布局（三栏 + 工具栏 + 状态栏）

```
┌──────────────────────────────────────────────────────────────┐
│ 工具栏：◀ ▶  | 路径面包屑 / 可编辑地址栏        搜索  视图切换  │
├──────────┬───────────────────────────────────┬───────────────┤
│ 侧栏     │ 主内容区                           │ 检查器        │
│ 收藏     │  列表 / 图标 / 分栏（Miller）视图     │ 预览 + 元数据  │
│ iCloud   │  多选、拖拽、右键菜单                 │ 可折叠        │
│ 设备     │                                   │               │
│ 标签     │                                   │               │
├──────────┴───────────────────────────────────┴───────────────┤
│ 状态栏：N 个项目，已选 M 个 · 可用空间                          │
└──────────────────────────────────────────────────────────────┘
```

### 1.3 核心功能范围（v0.1 必须有）
- 浏览：目录导航（前进/后退/上级）、路径栏、侧栏快捷位置、隐藏文件切换
- 视图：列表视图（名称/大小/种类/修改时间，可排序）、图标视图
- 操作：打开、重命名（回车）、复制/剪切/粘贴、删除到废纸篓、新建文件夹
- 选择：单击选中、Cmd 多选、Shift 范围选、全选、键盘上下移动
- 搜索：当前目录递归搜索（文件名模糊匹配）
- 拖拽：拖入拖出（与 Finder 互通）

### 1.4 后续版本（v0.2+）
- 分栏视图（Miller columns）、标签页、多窗口
- 快速预览（空格 Quick Look，调用 `QLPreviewPanel`）
- 压缩/解压、批量重命名
- 收藏/标签/智能文件夹
- 撤销/重做
- 主题（跟随系统深浅色）

---

## 2. 架构设计

### 2.1 分层

```
┌─────────────────────────────────────────────┐
│ UI 层 (gpui)   视图组件、布局、样式、动画       │  crates/ui
├─────────────────────────────────────────────┤
│ 状态层 (gpui Entity/Model)                   │  crates/state
│   AppModel：当前路径、历史、选择集、剪贴板      │
│   异步加载目录，发送事件刷新                   │
├─────────────────────────────────────────────┤
│ 领域层 (纯 Rust，不依赖 gpui)                 │  crates/core
│   fs：目录读取（ignore + walkdir）、排序过滤    │
│   trash：移到废纸篓                          │
│   search：文件名索引/模糊匹配                 │
│   watcher：notify 监听目录变化                │
├─────────────────────────────────────────────┤
│ 平台层 (platform)                            │  crates/platform
│   macOS：废纸篓、Quick Look、Finder 拖拽协议   │
│   NSImage 取系统图标、文件 kind 描述           │
└─────────────────────────────────────────────┘
```

**关键原则**
- `core` 不依赖 gpui，可以单测；文件系统操作全在后台线程，UI 线程只渲染
- 用 `Vec<Rc<FileEntry>>` 缓存当前目录条目，避免每帧 `stat`
- 图标缓存：`HashMap<PathBuf, Image>` + LRU，系统图标通过 `NSWorkspace iconForFile:` 取，转成 gpui `Image`

### 2.2 依赖清单

| 用途 | crate |
|---|---|
| UI 框架 | `gpui`（git） |
| 目录遍历（尊重 .gitignore/隐藏） | `ignore` |
| 文件监听 | `notify` |
| 移到废纸篓 | `trash` |
| 模糊搜索 | `fuzzy-matcher` 或 `nucleo-matcher` |
| 文件类型识别 | `mime_guess` / 自写扩展名表 |
| 错误处理 | `anyhow` / `thiserror` |
| 日志 | `log` + `env_logger` |
| macOS 桥接 | `objc2` + `objc2-foundation` + `objc2-app-kit` |
| 时间格式 | `chrono` 或 `time` |

---

## 3. 里程碑

### M1 — 骨架跑起来（第 1 周）
- [x] `cargo init`，引入 gpui，跑通空窗口
- [x] 三栏布局骨架：侧栏 / 内容区 / 检查器（纯静态）
- [x] 工具栏 + 状态栏占位
- [x] `core::fs::read_dir(path) -> Vec<FileEntry>`（含单测）
- [x] 内容区用 `list()` 渲染当前目录，启动时显示 HOME
- **验收**：启动即可看到家目录列表，窗口缩放布局正常

### M2 — 导航与选择（第 2 周）
- [x] 双击/Cmd+↓ 进入目录，Cmd+↑ 回上级
- [x] 前进/后退历史栈
- [x] 路径面包屑显示，点击跳转
- [x] 单击选中、Cmd 多选、Shift 范围选、方向键移动
- [x] 异步加载目录，加载中显示占位，避免卡 UI
- [x] `notify` 监听当前目录，外部变化自动刷新
- **验收**：在深层目录中连续导航无卡顿，Finder 里改动能实时反映

### M3 — 文件操作（第 3 周）
- [x] 打开文件（`open`）
- [ ] 打开方式子菜单（需要 NSWorkspace 桥接，放到 M4/M5）
- [x] 回车重命名（行内编辑）、Esc 取消
- [x] Cmd+C / Cmd+X / Cmd+V，复制/移动带冲突提示
- [x] 删除到废纸篓（`trash` crate），Cmd+Delete
- [x] 新建文件夹（Cmd+Shift+N）
- [x] 右键上下文菜单（与快捷键一致）
- [x] 操作结果用 toast / 状态栏提示反馈
- **验收**：所有操作都有即时反馈，误删可从废纸篓恢复

### M4 — 视图与搜索（第 4 周）
- [x] 列表视图列排序（点表头切换升/降）
- [x] 图标视图（网格，缩放可调）
- [x] 系统文件图标接入 + 图标缓存
- [x] 搜索框：当前目录递归、模糊匹配、实时结果
- [x] 显示/隐藏隐藏文件（Cmd+Shift+.）
- [x] 检查器：选中项预览、大小、日期、权限
- **验收**：1 万文件的目录滚动 60fps，搜索输入无卡顿（待大目录实测）

### M5 — 拖拽与打磨（第 5 周）
- [x] 内部拖拽移动/复制（同卷移动，跨卷复制）
- [x] 拖出到 Finder / 其他 App（`NSPasteboardItem` file URL）
- [x] 拖入从 Finder
- [x] hover / 选中过渡动画、焦点环样式
- [x] 深浅色跟随系统、强调色 token 化
- [x] 键盘快捷键总览（Cmd+/ 或帮助菜单）
- **验收**：与 Finder 互通拖拽，视觉上无生硬切换

### M6 — v0.1 发布（第 6 周）
- [x] 应用 bundle：图标、Info.plist、`codesign` + 本地 `cargo bundle` 产物
- [x] 性能回归：大目录、深递归搜索内存占用
- [x] 崩溃场景排查：无权限目录、网络卷断开、文件被并发删除
- [x] 写 README、截图、快捷键表
- **验收**：可分发 DMG，日常可替代 Finder 做基础浏览 ✅ `scripts/build-app.sh` 产出 `dist/Explorer.dmg`（ad-hoc 签名）

---

## 4. 工程规范

- **代码组织**：workspace，`crates/core`（纯逻辑）、`crates/platform`（macOS 桥接）、`crates/app`（gpui UI 与入口）
- **测试**：`core` 全部单测；UI 层用 gpui 的测试工具做基本交互测试；每个里程碑结束跑一遍手动验收清单
- **格式**：`cargo fmt` + `cargo clippy -- -D warnings`，提交前必须过
- **提交**：小步提交，每个提交对应计划中一个勾选项，信息格式 `M2: 支持前进后退历史`
- **风险点**
  - GPUI API 不稳定 → 锁 rev，升级时单独一个提交
  - gpui 渲染 `NSImage` 需要转换 → 早期做 spike（M1 末尾）
  - 系统图标与 Quick Look 需 objc 桥接 → 放到 platform 层隔离，不污染 UI 代码

---

## 5. 第一步要做的事（M1 第一天）

1. 安装 Rust，`cargo init`，加 gpui git 依赖，跑通空窗口
2. 定 `FileEntry` 结构（路径、名称、is_dir、size、modified、hidden）
3. 写 `core::fs::read_dir`，带单测
4. 在窗口里用 `list()` 渲染出来

---

## 7. v0.2 增量（用户驱动）

- [x] 原生菜单栏（⌘Q/⌘H/⌘W/⌘M、视图/排序/外观/语言勾选态）、i18n（简体中文）、手动深浅色
- [x] 分栏视图（⌘3）、双指滑动导航、图标随缩放、轴向锁定
- [x] AI 语义搜索：LLM 查询理解 + 本地索引打分；首次引导配置 API Key；✨ 开关记忆状态
- [ ] 列宽可拖拽调整
- [ ] 系统剪贴板互通（与 Finder ⌘C/⌘V）
- [ ] 空格 Quick Look 预览
- [ ] 标签页 / 多窗口

---

## 8. 改名与品牌（v0.3）

- [x] 项目更名为 **Rust Finder**：包名 `rust-finder-core` / `rust-finder-platform` / `rust-finder-app`，二进制 `RustFinder`
- [x] 应用 bundle `Rust Finder.app`、bundle id `com.liuclo.RustFinder`、DMG `RustFinder.dmg`
- [x] 配置目录迁移：`~/Library/Application Support/Explorer` → `RustFinder`，首次启动自动搬运（含 API Key）
- [x] 新图标：程序化绘制（访达蓝 + 白色文件夹 + Ferris 的眼睛与钳子 + 微笑）
- [x] 窗口标题、菜单栏文案、日志前缀（`[rust-finder]`）、启动目录环境变量 `RUST_FINDER_START_DIR`
- [x] 图标换成透明背景的 Ferris 版本；`make_iconset` 自动识别透明素材
- [x] 双语文档：`README.md`（英文）与 `README-zh.md`（中文），覆盖功能、架构、AI 搜索原理、快捷键、打包、限制与排错
