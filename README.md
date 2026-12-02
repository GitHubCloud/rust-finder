# Rust Finder

一个用 **Rust + GPUI** 从零打造的 macOS 文件管理器：界面干净清爽，操作便捷人性，定位是 Finder 的轻量替代 + AI 语义搜索。

**名字**：Rust Finder = Finder 式的文件管理 + Rust（吉祥物 Ferris）。应用图标是访达的蓝色圆角与白色文件夹，配上 Ferris 从文件夹后探出的眼睛和钳子——图标由代码程序化绘制（[make_icon.rs](crates/platform/examples/make_icon.rs)），不依赖任何设计资源。

> 状态：**v0.1.0**（M1–M6 全部完成；可打包为 .app / DMG）。项目处于早期开发阶段，详见 [工作计划](PLAN.md)。

![Rust](https://img.shields.io/badge/rust-1.100-000000?logo=rust) ![Platform](https://img.shields.io/badge/macOS-14%2B-000000?logo=apple) ![GPUI](https://img.shields.io/badge/GPUI-zed%40b47d928-blue)

---

## 目录

- [设计理念](#设计理念)
- [功能](#功能)
- [界面布局](#界面布局)
- [环境要求](#环境要求)
- [快速开始](#快速开始)
- [构建与运行](#构建与运行)
- [工程规范](#工程规范)
- [项目结构](#项目结构)
- [技术决策](#技术决策)
- [路线图](#路线图)

---

## 设计理念

1. **干净清爽** — 大量留白、统一的 8px 栅格、系统字体（SF Pro）、克制的强调色，侧栏 / 工具栏 / 状态栏使用独立的低对比底色，内容区永远是主角。自动跟随系统深浅色。
2. **操作便捷** — 所有高频操作都有快捷键，鼠标和键盘都不需要切换"模式"。
3. **人性化** — 操作有即时反馈（hover / 选中 / 过渡），危险操作有确认，删除先进废纸篓可恢复。

---

## 功能

### 已实现（M1 – M6 + v0.2 进行中）

| 功能 | 说明 |
|---|---|
| 三栏布局 | 侧栏（收藏 / 位置，点击跳转）、主内容区、检查器，自适应窗口 |
| 目录列表 | 启动时列出用户主目录；Finder 风格排序（文件夹优先、不区分大小写） |
| 列表列 | 名称、大小（二进制单位，如 `1.5 KB`）、种类、修改时间 |
| 异步加载 | 目录在后台线程读取，UI 不卡顿；加载中状态栏显示 `Loading…` 并淡化内容 |
| 自动刷新 | 用 `notify` 监听当前目录，Finder / 终端里的增删改名 150ms 内自动反映，保留光标、选中与滚动位置 |
| 导航 | 双击 / `⌘↓` / `→` 进入目录，`⌘↑` 回上级，`⌘[` 后退，`⌘]` 前进，**双指左滑后退 / 右滑前进**，面包屑点击跳转 |
| 选择 | 单击、`⌘` 多选切换、`⇧` 范围选、`↑↓` 移动光标、`⇧↑↓` 扩展、`Home` / `End` 跳转、`⌘A` 全选、`Esc` 取消 |
| 打开 | 双击文件用系统默认应用打开 |
| 隐藏文件 | 默认隐藏 `.` 开头文件，`⌘⇧.` 切换 |
| 检查器 | 单选显示名称 / 种类 / 大小 / 修改时间 / 位置；多选显示数量、文件夹 / 文件数、总大小 |
| 深浅色 | 跟随系统外观自动切换 |
| 虚拟化列表 | 基于 GPUI `list()`，大目录只渲染可见行 |
| 错误提示 | 目录无法打开时在内容区显示原因 |

| 打开文件 | 双击 / `⌘O` / `⌘↓` 用系统默认应用打开 |
| 重命名 | `Enter` 行内编辑（预选不含扩展名的部分，支持中文 IME），`Enter` 确认、`Esc` 取消、点击其他位置自动确认 |
| 复制 / 剪切 / 粘贴 | `⌘C` / `⌘X` / `⌘V`；剪切项淡化显示；粘贴遇同名自动保留两者（`名称 2`），不覆盖 |
| 移到废纸篓 | `⌘⌫`，可从废纸篓恢复 |
| 新建文件夹 | `⌘⇧N`，自动唯一命名 |
| 复制副本 | `⌘D`，生成 `名称 copy` |
| 右键菜单 | 条目菜单：打开 / 重命名 / 复制副本 / 拷贝 / 剪切 / 粘贴 / 新建文件夹 / 移到废纸篓；空白处菜单：新建文件夹 / 粘贴 / 全选。点击外部或 `Esc` 关闭 |
| 操作反馈 | 状态栏居中显示结果（蓝色）或错误（红色），4 秒后消失；操作产生的条目自动选中 |

| 列排序 | 点表头 Name / Size / Kind / Date Modified 切换排序与方向；文件夹始终在前；选中项跟随条目 |
| 系统图标 | `NSWorkspace` 取系统图标（`explorer-platform` crate），后台加载并缓存；列表 16px、检查器 64px、网格 48px |
| 图标视图 | `⌘1` 列表 / `⌘2` 网格（工具栏也可切换），`⌘+` / `⌘-` 缩放；网格中 `←→` 移一格、`↑↓` 移一行 |
| 分栏视图 | `⌘3`（Finder 同款 Miller 分栏）：每列一个文件夹，点文件夹展开下一列，`→` 进入、`←` 回到父列并选中来时的文件夹；拷贝/删除/重命名/拖放/检查器全部可用 |
| 递归搜索 | `⌘F` 聚焦搜索框；多线程遍历（尊重 `.gitignore`，跳过 `node_modules`/`target` 等缓存目录）；模糊匹配，按相关度排序，结果显示相对路径；`Esc` 清空 |
| 检查器 | 大图标、种类、大小 / 文件夹条目数（后台计数）、修改时间、权限（`rw-r--r-- (644)`）、位置；多选显示数量与总大小 |
| 长文件名 | 列表中段省略并 hover 显示全名；重命名框自动换行、行高自适应 |

| 拖放 | 拖动选中项（整个选区一起拖）放到文件夹 / 侧栏 / 面包屑 / 空白处；`⌥` 拖 = 复制；从 Finder 拖入同卷移动、跨卷复制；可拖出到 Finder（原生文件拖拽） |
| 快捷键总览 | `⌘/` 或 `?` 打开分组面板，`Esc` 关闭 |
| 原生菜单栏 | Explorer / 文件 / 编辑 / 视图 / 前往 / 窗口 / 设置 / 帮助；⌘Q 退出、⌘H 隐藏、⌘W 关闭、⌘M 最小化均由系统菜单提供；视图、排序、外观、语言带 ✓ 勾选态 |
| 动画 | 检查器随选中项淡入，状态栏提示、快捷键面板淡入 |
| 强调色 | 跟随系统设置（System Settings › Appearance），选中、菜单高亮、拖影全部使用系统强调色 |

| 多语言 | 简体中文 / English；默认跟随系统 `LANG`，可在 ⚙ 设置菜单中固定（即时生效） |
| 外观 | 跟随系统 / 浅色 / 深色，⚙ 设置菜单切换，即时生效并持久化 |
| 设置 | 保存在 `~/Library/Application Support/RustFinder/config.json`（首次启动自动从旧版 `Explorer/` 迁移）（外观、语言、LLM Key、AI 开关、引导标记），损坏或缺失时回退默认值 |

| AI 语义搜索 | 搜索框右侧 ✨ 开关；开启后用自然语言描述（如“我昨天做的那个PPT”），LLM 把它转成结构化过滤条件（类型 / 关键词 / 日期范围 / 大小 / **文件夹范围**），**在本机**对索引（≤2 万条）打分排序。提到项目名（如“chatbot-service 中的 markdown”）时会自动向上找到该文件夹并以它为索引根——只有查询本身离开电脑，文件列表不上传 |
| LLM 配置 | 首次启动弹出引导，保存或“稍后配置”后不再弹出；随时可在 菜单栏 › 设置 › AI 搜索设置 中配置。OpenAI 兼容接口（Base URL + 模型可填，默认 OpenAI gpt-4o-mini；DeepSeek、Moonshot、Ollama 均可）。Key 保存在本机 `config.json` |
| AI 开关记忆 | 有 Key 时默认开启，之后记住用户最后的开关状态；没有 Key 时按钮禁用，点击提示需要配置并打开设置 |

### 规划中

| 里程碑 | 功能 |
|---|---|
| **M6 发布** | `.app` 打包、签名、性能与崩溃场景排查、分发 DMG |
| **v0.2+** | 分栏（Miller columns）视图、标签页、多窗口、空格 Quick Look、压缩 / 解压、批量重命名、收藏 / 标签 / 智能文件夹、撤销 / 重做 |

---

## 界面布局

```
┌──────────────────────────────────────────────────────────────┐
│ 工具栏：‹ ›  | 当前目录名                 N items            │
├──────────┬───────────────────────────────────┬───────────────┤
│ 侧栏     │ 名称        大小   种类   修改时间   │ 检查器        │
│ 收藏     │ ▸ Documents                        │ (未选择)       │
│  位置    │ · Notes.md        4 KB  MD    —    │               │
│          │ · photo.png     1.2 MB  PNG   —    │               │
│          │                                   │               │
├──────────┴───────────────────────────────────┴───────────────┤
│ 状态栏：N items                                               │
└──────────────────────────────────────────────────────────────┘
```

---

## 环境要求

| 依赖 | 版本 | 说明 |
|---|---|---|
| macOS | 14+ | 仅支持 Apple Silicon / Intel 的较新系统，不兼容老版本 |
| Rust | stable（开发时 1.100.0） | 通过 [rustup](https://rustup.rs) 安装 |
| Command Line Tools | 任意近期版本 | `xcode-select --install` |

> **不需要完整 Xcode。** GPUI 默认在编译期用 `xcrun metal` 编译 Metal 着色器，那需要完整 Xcode；本项目开启了 `gpui_platform` 的 `runtime_shaders` feature，改为运行时编译，只需 Command Line Tools 即可。

---

## 快速开始

```bash
# 1. 安装 Rust（已安装可跳过）
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# 2. 安装 rustfmt / clippy（minimal profile 默认不带）
rustup component add rustfmt clippy

# 3. 克隆并运行
git clone <repo-url> && cd file-explorer
cargo run -p rust-finder-app
```

首次构建会拉取 Zed 仓库（GPUI 以 git 依赖引入）并编译数百个 crate，**大约需要 5–10 分钟**；之后增量构建只需几秒。

---

## 构建与运行

所有命令在仓库根目录执行。

### 开发构建

```bash
cargo run -p rust-finder-app            # 编译并启动（debug）
cargo build -p rust-finder-app          # 只编译 → target/debug/RustFinder
```

### 打包成 .app / DMG

```bash
scripts/build-app.sh            # release 构建 → dist/Rust Finder.app + dist/RustFinder.dmg
scripts/build-app.sh --skip-build   # 已经构建过，只打包
open "dist/Rust Finder.app"
```

脚本做的事：拷贝 release 二进制 → 写入 [packaging/Info.plist](packaging/Info.plist) → 生成应用图标（`crates/platform/examples/make_icon.rs` 用 `image` crate 画出 iconset，`iconutil` 转成 icns）→ `codesign` ad-hoc 签名 → `hdiutil` 打出压缩 DMG（内含 `/Applications` 快捷方式）。

> 签名是 **ad-hoc**（本机可运行，无公证人）。首次打开可能需要在"系统设置 › 隐私与安全性"里点"仍要打开"，或执行 `xattr -dr com.apple.quarantine "/Applications/Rust Finder.app"`。对外分发请用 Developer ID 签名并公证：`codesign --deep --sign "Developer ID Application: …"` + `notarytool`。

### 测试与检查

```bash
cargo test --workspace                                # 运行全部单测
cargo clippy --workspace --all-targets -- -D warnings  # 静态检查，警告视为错误
cargo fmt --all                                       # 格式化
```

`rust-finder-core` 的文件系统逻辑不依赖 UI，可单独测试：

```bash
cargo test -p rust-finder-core
```

### 沙箱 / CI 环境注意事项

如果 Cargo 的默认目录 `~/.cargo` 不可写（例如在某些受限沙箱中），可以把缓存放到项目内：

```bash
export CARGO_HOME="$PWD/.cargo-home"   # 已在 .gitignore 中
```

### 升级 GPUI

GPUI 仍在快速演进，API 变动频繁。本项目锁定 Zed 仓库的具体 commit（见根目录 [Cargo.toml](Cargo.toml) 的 `[workspace.dependencies]`）。升级步骤：

1. 查 Zed 主分支最新 commit：`https://api.github.com/repos/zed-industries/zed/commits/main`
2. 更根目录 `Cargo.toml` 中两处 `rev = "..."`
3. `cargo update`，修复编译错误，**单独一个提交**，提交信息注明新 rev

---

## 工程规范

- **分层**：文件系统逻辑全部放在 `rust-finder-core`（`lib.rs` 读取、`ops.rs` 操作），不依赖 gpui，必须可单测；UI 层只做渲染和事件分发
- **线程**：文件系统 I/O 不进 UI 线程（M2 起全部异步）
- **提交前**：`cargo fmt` + `cargo clippy -D warnings` + `cargo test` 必须全过
- **提交信息**：`<里程碑>: <做了什么>`，例如 `M2: 支持前进后退历史`
- **小步提交**：每个提交对应 [PLAN.md](PLAN.md) 中的一个勾选项

---

## 项目结构

```
file-explorer/
├── Cargo.toml                 # workspace 根：成员、共享依赖、profile
├── PLAN.md                    # 工作计划与进度看板（唯一的进度来源）
├── packaging/                 # Info.plist、应用图标（iconset → icns）
├── scripts/build-app.sh       # 一键打包 .app + DMG
├── crates/
│   ├── core/                  # rust-finder-core：纯逻辑，无 UI 依赖
│   │   └── src/{lib,ops,ai,search}.rs  #   FileEntry、read_dir、sort、format_size、format_modified；ops：重命名/复制/移动/副本/新建/废纸篓
│   ├── platform/               # rust-finder-platform：macOS 桥接（NSWorkspace 图标、系统强调色），隔离 objc 调用
│   └── app/                    # rust-finder-app：GPUI 入口与视图（二进制名 RustFinder）
│       └── src/
│           ├── main.rs        #   入口：创建窗口
│           ├── explorer.rs    #   主视图：状态、异步加载、导航、选择、文件操作、右键菜单、渲染
│           ├── text_input.rs  #   文本输入（IME、选择、光标、换行），用于重命名与搜索框
│           ├── icons.rs       #   系统图标缓存（按文件夹/扩展名/路径 + 尺寸）
│           ├── selection.rs   #   选择集逻辑（纯逻辑，带测试）
│           ├── history.rs     #   前进 / 后退栈（纯逻辑，带测试）
│           └── theme.rs       #   设计 token（颜色、字体），跟随系统外观
└── target/                    # 构建产物（gitignore）
```

`crates/platform` 承载所有 objc/AppKit 调用（目前是系统图标，后续 Quick Look、Finder 拖拽协议也放这里），UI 代码只碰纯 Rust 类型。

---

## 技术决策

| 决策 | 选择 | 原因 |
|---|---|---|
| UI 框架 | **GPUI**（Zed 的 GPU 渲染框架） | Rust 原生、Metal 渲染、声明式 + 响应式 Entity 模型，性能足够支撑大目录 |
| GPUI 引入方式 | git 依赖 + 锁定 commit | crates.io 上的 0.2.2 已是一年前版本；锁 rev 避免上游 API 变动突然破坏构建 |
| 着色器 | `runtime_shaders` | 无需完整 Xcode，降低贡献门槛 |
| 平台层 | `gpui_platform` 只开 `font-kit` | macOS 用 Metal 渲染，`font-kit` 负责系统字体光栅化；wayland / x11 不需要 |
| 目录遍历 | M1 用 `std::fs`，后续换 `ignore` crate | `ignore` 并行遍历且尊重 `.gitignore` / 隐藏规则，用于递归搜索 |
| 目标系统 | macOS 14+ | 用户确认无需兼容老版本，可用更新的系统 API |

### 计划引入的依赖

| 用途 | crate |
|---|---|
| 目录遍历 | `ignore`（M4 递归搜索时引入） |
| 文件监听 | `notify`（已引入） |
| 移到废纸篓 | `trash`（已引入） |
| 模糊搜索 | `nucleo-matcher` |
| macOS 桥接 | `objc2` + `objc2-foundation` + `objc2-app-kit`（已引入） |
| 模糊匹配 | `fuzzy-matcher`（已引入） |
| 并行目录遍历 | `ignore`（已引入） |
| 时间格式化 | `chrono`（已引入） |
| LLM 调用 | `ureq`（OpenAI 兼容 chat 接口，后台线程） |

---

## 路线图

详细的任务拆分、验收标准见 [PLAN.md](PLAN.md)。

| 里程碑 | 内容 | 状态 |
|---|---|---|
| M1 | 骨架跑起来：窗口、三栏布局、渲染 HOME | ✅ 完成 |
| M2 | 导航与选择 | ✅ 完成 |
| M3 | 文件操作 | ✅ 完成 |
| M4 | 视图与搜索 | ✅ 完成 |
| M5 | 拖拽与打磨 | ✅ 完成 |
| M6 | v0.1 发布 | ✅ 完成 |

---

## 许可证

MIT
