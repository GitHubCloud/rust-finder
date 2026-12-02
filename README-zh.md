# Rust Finder

**用 Rust + GPUI 从零打造的 macOS 文件管理器：界面干净、操作顺手、键盘优先，并带自然语言 AI 搜索。**

<p align="left">
  <img src="packaging/icon-source.png" width="112" alt="Rust Finder 图标">
</p>

<p>
  <img alt="Rust" src="https://img.shields.io/badge/rust-1.100-000000?logo=rust">
  <img alt="macOS" src="https://img.shields.io/badge/macOS-14%2B-000000?logo=apple">
  <img alt="GPUI" src="https://img.shields.io/badge/GPUI-zed%40b47d928-2f6fdb">
  <img alt="License" src="https://img.shields.io/badge/license-MIT-green">
</p>

[English](README.md) · [路线图与进度看板](PLAN.md)

---

## 名字的由来

- **Finder** —— 交互模型：列表 / 图标 / 分栏视图、面包屑、行内重命名、拖放、检查器、废纸篓。
- **Rust** —— 语言、性能模型，以及吉祥物：图标是访达的蓝色圆角 + 白色文件夹，**Ferris 螃蟹**从文件夹后探出眼睛和钳子。图标由**代码生成**（[make_iconset.rs](crates/platform/examples/make_iconset.rs)），仓库里没有二进制设计稿。

一切都是原生的：界面由 GPUI 用 Metal 渲染，AppKit 只用于系统图标、强调色和菜单栏。

---

## 目录

1. [设计原则](#设计原则)
2. [界面布局](#界面布局)
3. [功能总览](#功能总览)
4. [键盘快捷键](#键盘快捷键)
5. [安装](#安装)
6. [环境要求](#环境要求)
7. [构建与运行](#构建与运行)
8. [打包（.app / DMG / 图标）](#打包app--dmg--图标)
9. [配置与数据](#配置与数据)
10. [AI 语义搜索详解](#ai-语义搜索详解)
11. [架构](#架构)
12. [性能设计](#性能设计)
13. [测试与代码质量](#测试与代码质量)
14. [已知限制](#已知限制)
15. [故障排查](#故障排查)
16. [路线图](#路线图)
17. [许可](#许可)

---

## 设计原则

1. **干净清爽** —— 大量留白、统一的 8px 栅格、系统字体、克制的强调色；侧栏 / 工具栏 / 状态栏共用一种低对比底色，让内容区成为主角。深浅色跟随系统，强调色跟随 **系统设置 › 外观**。
2. **操作便捷** —— 所有高频操作都有快捷键，鼠标和键盘都不需要切换“模式”；hover、选中、拖拽状态即时反馈。
3. **人性化** —— 删除先进废纸篓，绝不覆盖已有文件（同名自动“保留两者”），危险操作一定给出结果反馈。
4. **本地优先** —— 文件列表永不出本机。AI 搜索只把你的一句话（加上今天的日期、当前目录路径）发给你配置的模型。

---

## 界面布局

```
┌──────────────────────────────────────────────────────────────┐
│ ‹ ›   Macintosh HD › 用户 › you › 文档      ☰ ▦ ǁ  🔍 ✨      │  工具栏
├──────────┬───────────────────────────────────┬───────────────┤
│ 个人收藏 │ 名称        大小   种类   修改时间 │ 检查器        │
│          │ ▸ 项目                             │ 图标、种类、  │
│ 位置     │ · 笔记.md    4 KB  MD   10:32      │ 大小、日期、  │
│          │ · 照片.png   1.2 M PNG  09:14      │ 权限、位置    │
├──────────┴───────────────────────────────────┴───────────────┤
│ [调试日志面板 —— 仅调试模式显示]                               │
│ 12 个项目，已选 2 个                    /Users/you/Documents   │  状态栏
└──────────────────────────────────────────────────────────────┘
```

---

## 功能总览

### 浏览与导航

| 功能 | 说明 |
|---|---|
| 三栏窗口 | 侧栏（收藏 / 位置）、内容区、可折叠检查器 |
| 异步加载 | 目录在后台线程读取；过期结果按 generation 丢弃，快速连点也不会显示错内容 |
| 历史 | 后退 / 前进栈，`⌘[` `⌘]` 或双指滑动（左滑后退、右滑前进） |
| 面包屑 | 可点击跳转；路径过长时自动收缩并从左侧裁切，当前目录名始终可见 |
| 侧栏快捷位置 | 桌面 / 文稿 / 下载 / 图片，加上主目录与磁盘根；本身也是拖放目标 |
| 实时刷新 | `notify` 监听当前目录，外部改动 150ms 内刷新，并保持光标、选中和滚动位置 |
| 隐藏文件 | `⌘⇧.` 切换 `.` 开头文件 |
| 排序 | 点表头切换 名称 / 大小 / 种类 / 修改时间，再点反向；文件夹始终在前；选中项跟随条目而非行号 |

### 三种视图

| 视图 | 快捷键 | 说明 |
|---|---|---|
| 列表 | `⌘1` | 名称、大小、种类、修改时间；虚拟化渲染 |
| 图标 | `⌘2` | 网格虚拟化；`⌘+` / `⌘-` 同时缩放单元格与图标（24–96px） |
| 分栏 | `⌘3` | 访达式 Miller 分栏：每列一个文件夹，单击文件夹即展开为下一列；列的空白处也是拖放目标；列条横向滚动并自动滚到最新列 |

### 选择

单击、`⌘` 点按切换、`⇧` 点按范围、`⌘⇧` 追加范围、方向键移动（网格里按格 / 按行）、`⇧`+方向键扩展、`Home`/`End` 首尾、`⌘A` 全选、`Esc` 取消。键盘光标有独立描边，并始终滚动到可见区域。

### 文件操作

| 操作 | 方式 | 行为 |
|---|---|---|
| 打开 | 双击、`⌘O`、`⌘↓`、`→` | 文件夹进入，文件交给系统默认应用（`open`） |
| 重命名 | `Enter` 或右键菜单 | 行内编辑，预选不含扩展名的部分；**支持中文 IME**；超长名称在名称列内换行、行高自适应；`Enter` 确认、`Esc` 取消、点击别处确认 |
| 拷贝 / 剪切 / 粘贴 | `⌘C` `⌘X` `⌘V` | 应用内剪贴板；剪切项淡化显示；同名冲突**保留两者**（`名称 2.扩展名`），绝不覆盖 |
| 创建副本 | `⌘D` | `名称 copy.扩展名` |
| 新建文件夹 | `⌘⇧N` | “未命名文件夹”，自动唯一命名 |
| 移到废纸篓 | `⌘⌫` | 可从废纸篓恢复 |
| 右键菜单 | 条目 / 空白处 | 条目：打开、重命名、创建副本、拷贝、剪切、粘贴、新建文件夹、移到废纸篓；空白：新建文件夹、粘贴、全选；输入框内为 剪切 / 拷贝 / 粘贴 / 全选 |
| 结果反馈 | 状态栏 | 成功蓝色、失败红色并给出具体原因，4 秒；操作产生的条目自动选中 |

### 拖放

- 拖动选中项（或只拖动抓取的那一行），拖影显示数量或文件名。
- 可放到：文件夹行、侧栏项、面包屑、内容区空白处、任意分栏列的空白处。
- 按住 `⌥` 拖放为复制；否则遵循访达规则（同卷移动、跨卷复制）。
- **从访达拖入**：窗口任意位置都接受外部文件（`ExternalPaths`）。
- **拖出到访达 / 其它应用**：提供原生文件拖拽（`FileDragPaths`），可以直接拖进访达、邮件、Slack 等。

### 搜索

| | |
|---|---|
| 模糊搜索 | `⌘F` 聚焦搜索框。多线程遍历（`ignore`，尊重 `.gitignore`，跳过 `node_modules`、`target`、`Pods`、`__pycache__` 等），模糊匹配文件名（`fuzzy-matcher`），按相关度排序，上限 500 条，150ms 防抖；结果显示相对路径 |
| AI 搜索 | 搜索框里的 `✨`。先让 LLM 把查询变成过滤条件，再在**本机**索引上打分。详见[下文](#ai-语义搜索详解) |
| AI 开关记忆 | 有 API Key 时默认开启；记住你最后一次的开关状态。没有 Key 时按钮禁用并说明需要配置 |
| 状态栏 | `12 个项目`、`已选 3 个`、`AI · “我昨天做的那个PPT”的 7 个结果`、`AI 搜索中…` |

### 检查器

大图标、种类、大小（文件）或项目数（文件夹，后台统计并缓存）、修改时间、POSIX 权限（`rw-r--r-- (644)`）、位置；多选时显示文件夹 / 文件数量与总大小。切换选中项时内容淡入。

### 系统集成

- **原生菜单栏**：Rust Finder / 文件 / 编辑 / 视图 / 前往 / 窗口 / 设置 / 帮助，带快捷键与勾选态（视图、排序、外观、语言）。`⌘Q` `⌘H` `⌘W` `⌘M` 正是由它提供。
- **外观**：菜单里可切换 跟随系统 / 浅色 / 深色 并持久化；系统外观变化会被监听并立即重绘。
- **强调色**：读取 `NSColor.controlAccentColor`（缓存 1 秒），选中高亮、菜单高亮、拖影都跟随系统强调色。
- **多语言**：简体中文与 English；默认跟随 `LANG`/`LANGUAGE`，也可在菜单里固定。文案在使用处成对书写 `tr!("English", "中文")`。
- **Tooltip**：被截断的名称悬停显示全名。

### 开发者便利

- **调试模式**（菜单 › 设置 › 调试模式，持久化）：状态栏上方出现日志面板，同时输出到 `stderr`。记录导航、`read_dir` 耗时、模糊 / AI 搜索细节（过滤器 JSON、索引规模、命中数、耗时）以及文件操作结果。
- `RUST_FINDER_START_DIR=/some/dir` 指定启动目录。

---

## 键盘快捷键

**导航**

| 快捷键 | 动作 |
|---|---|
| `⌘↑` | 上一层文件夹 |
| `⌘[` / 双指左滑 | 后退 |
| `⌘]` / 双指右滑 | 前进 |
| `⌘↓` / `⌘O` / `→` | 打开所选项目 |
| `⌘1` `⌘2` `⌘3` | 列表 / 图标 / 分栏视图 |
| `⌘+` `⌘-` | 放大 / 缩小图标 |
| `⌘F` | 搜索当前文件夹 |

**选择**

| 快捷键 | 动作 |
|---|---|
| `↑ ↓ ← →` | 移动（网格按格 / 按行；分栏中 `←` 回到父列） |
| `⇧` + 方向键 | 扩展选择 |
| `⌘` 点按 / `⇧` 点按 | 切换 / 范围 |
| `⌘A` | 全选 |
| `Home` / `End` | 第一项 / 最后一项 |
| `Esc` | 取消选择、关闭菜单 |

**文件**

| 快捷键 | 动作 |
|---|---|
| `Enter` | 重新命名 |
| `⌘C` `⌘X` `⌘V` | 拷贝 / 剪切 / 粘贴（焦点在输入框时作用于文本） |
| `⌘D` | 创建副本 |
| `⌘⇧N` | 新建文件夹 |
| `⌘⌫` | 移到废纸篓 |
| 拖拽 / `⌥` 拖拽 | 移动 / 复制 |

**应用**

| 快捷键 | 动作 |
|---|---|
| `⌘Q` | 退出 |
| `⌘H` | 隐藏 |
| `⌘W` | 关闭窗口 |
| `⌘M` | 最小化 |
| `⌘/` 或 `?` | 快捷键总览 |

---

## 安装

1. 下载 `RustFinder.dmg`（见 releases，或自行打包）。
2. 打开 DMG，把 **Rust Finder** 拖进 `/Applications`。
3. 构建是 **ad-hoc 签名**，首次打开需要：
   - 系统设置 › 隐私与安全性 › 点“仍要打开”，或
   - `xattr -dr com.apple.quarantine "/Applications/Rust Finder.app"`

> 对外分发需要 Developer ID 签名并公证：
> `codesign --deep --force --sign "Developer ID Application: …" "Rust Finder.app"`，然后 `notarytool submit`。

---

## 环境要求

| 依赖 | 版本 | 说明 |
|---|---|---|
| macOS | 14+ | Apple Silicon 或 Intel |
| Rust | stable（开发用 1.100） | 通过 [rustup](https://rustup.rs) 安装 |
| Command Line Tools | 近期版本 | `xcode-select --install` |

**不需要完整 Xcode。** GPUI 默认在构建期用 `xcrun metal` 编译 Metal 着色器；本项目开启了 `gpui_platform` 的 `runtime_shaders`，改为运行时编译，只需 Command Line Tools。

---

## 构建与运行

```bash
# 开发
cargo run -p rust-finder-app
RUST_FINDER_START_DIR=/some/dir cargo run -p rust-finder-app

# 发布二进制
cargo build --release -p rust-finder-app
./target/release/RustFinder
```

首次构建会拉取 Zed 仓库（GPUI 以 git 依赖引入）并编译数百个 crate，约 5–10 分钟；之后增量构建只需几秒。

**沙箱 / CI 环境**：如果 `~/.cargo` 不可写，把 Cargo 缓存放进项目（已在 `.gitignore` 中）：

```bash
export CARGO_HOME="$PWD/.cargo-home"
```

**升级 GPUI**：GPUI 没有稳定 API，工作区在根 [Cargo.toml](Cargo.toml) 锁定一个 Zed commit。升级步骤：查最新主干 commit → 改两处 `rev` → `cargo update` → 修编译错误 → **单独一个提交**。

---

## 打包（.app / DMG / 图标）

```bash
scripts/build-app.sh                # release 构建 → dist/Rust Finder.app + dist/RustFinder.dmg
scripts/build-app.sh --skip-build   # 只打包
open "dist/Rust Finder.app"
```

脚本做的事：

1. `cargo build --release -p rust-finder-app`
2. 用 [packaging/Info.plist](packaging/Info.plist) 组装 `Rust Finder.app`（`com.liuclo.RustFinder`，最低 macOS 14）
3. 生成图标：`rust-finder-platform --example make_iconset packaging/icon-source.png packaging/rust-finder.iconset`，再 `iconutil -c icns`
4. `codesign --force --deep --sign -`（ad-hoc）
5. `hdiutil create … UDZO` 输出 `dist/RustFinder.dmg`，内含 `/Applications` 快捷方式

**图标生成** 兼容两类素材：

- **已带透明背景**（四角 alpha 为 0）→ 直接缩放出 10 个尺寸；
- **白底 + 投影**（早期程序化绘制的那版）→ 检测画面边界，用圆角矩形遮罩切掉外部（保留画面内部的白色），补 7.5% 边距以符合 macOS 比例，再用 Lanczos 重采样。

参考素材在 [packaging/icon-source.png](packaging/icon-source.png)，换图标只需替换该文件后重跑脚本。

---

## 配置与数据

`~/Library/Application Support/RustFinder/config.json`（首次保存时创建；会从改名前 `Explorer/` 目录自动迁移）：

```json
{
  "appearance": "system",        // system | light | dark
  "language": "system",          // system | en | zh-CN
  "llm": {
    "api_key": "sk-…",
    "base_url": "https://api.deepseek.com/v1",
    "model": "deepseek-chat"
  },
  "ai_search": true,             // 未切换过时为 null
  "onboarding_done": true,       // 首次引导只展示一次
  "debug": false
}
```

- 缺失或损坏时回退默认值；未知字段会被忽略，新版本向后兼容。
- API Key **以明文**保存在你的用户目录下的配置文件中，只会发送到你配置的 Base URL。
- 首次启动会弹一次配置引导；保存或“稍后配置”后不再弹出，之后可随时用 **菜单 › 设置 › AI 搜索设置…** 打开。

---

## AI 语义搜索详解

```
“我昨天做的那个PPT”
        │
        │  (1) 理解：只有这句话 + 今天日期 + 当前目录离开本机
        ▼
   大模型（OpenAI 兼容 /chat/completions，temperature 0，30 秒超时）
        │
        │  (2) 结构化过滤器（JSON）
        ▼
 {"kinds":["ppt","pptx","key"], "keywords":[], "after":"2026-12-01",
  "before":"2026-12-02", "size_hint":null, "folders":[]}
        │
        │  (3) 本地索引 + 打分（不联网、不上传文件列表）
        ▼
   排序后的结果 → 普通结果列表（可打开、重命名、拖放、删除……）
```

### 过滤器字段

| 字段 | 类型 | 含义 |
|---|---|---|
| `kinds` | `string[]` | 小写扩展名（不带点）。空数组 = 任意类型。 |
| `keywords` | `string[]` | 应出现在**文件名**里的短片段；语义不确定时中英文各给几种。全部命中会额外加分。 |
| `after` / `before` | `date \| null` | 修改时间的本地日期范围（含边界）；“昨天”“上周”这类相对时间由模型解析。 |
| `size_hint` | `"small" \| "medium" \| "large" \| null` | < 1 MB / 1–100 MB / > 100 MB。 |
| `folders` | `string[]` | 请求里点名的文件夹或项目名，如 `["chatbot-service"]`。 |

### 文件夹范围

`folders` 非空时，应用会**从当前目录向上最多 6 层**查找名字包含这些提示的直属子目录，命中第一层即生效：

- 索引**直接从命中的文件夹建立**（而不是它的父目录——像 `~/Documents` 这种有几十万条目的父目录，在索引上限内根本走不到目标文件夹）；
- 结果只保留这些文件夹下的条目；
- 调试日志会打印 `AI folder scope ["chatbot-service"] -> /Users/…/chatbot-service`。

一个都没命中时，日志会记录未命中，并退回当前文件夹。

### Prompt 设计

系统提示（在 [ai.rs](crates/core/src/ai.rs)）给模型：今天的日期、当前目录、精确的 JSON 结构、扩展名 / 关键词 / 日期 / 大小 / 文件夹的规则、“宁可留空也不要臆造约束”的要求，以及三个示例。回复解析是宽松的（能从散文或代码块里抽取 JSON），随后归一化：扩展名转小写去重，文件夹名去空白、转小写、去重。

### 打分与上限

- 类型命中 +6，每个关键词命中 +10（全部命中再 +10），落在日期范围内 +4（且最近一周内再 +2），大小提示 +3；不满足硬性条件的条目直接丢弃。
- 当前目录索引上限 20 000 条，范围文件夹每个 50 000 条，结果上限 500 条。达到上限时调试日志会标注 `(truncated …)`，让“搜不到”可解释。
- 模型调用失败时，状态栏显示具体错误，并**自动回退到普通模糊搜索**——始终有结果。

### 调试 AI 搜索

打开 **调试模式** 后观察日志：

```
AI search “chatbot-service 中的 json” → https://…/compatible-mode/v1
AI filter (llm 812 ms): {"kinds":["json"],"keywords":[],…,"folders":["chatbot-service"]}
AI folder scope ["chatbot-service"] -> /Users/…/Documents/chatbot-service
AI index [/Users/…/chatbot-service]: 108 entries in 1 ms
AI result: 6 matches in 0 ms
```

---

## 架构

```
crates/
├── core/       rust-finder-core      纯逻辑，不依赖 UI
│   ├── lib.rs        FileEntry、read_dir（访达排序）、format_size、format_modified、permission_string
│   ├── ops.rs        重命名 / 复制 / 移动 / 副本 / 新建 / 废纸篓，唯一命名，TransferReport
│   ├── search.rs     并行遍历（ignore，尊重 gitignore）、模糊匹配、范围索引收集
│   └── ai.rs         AiFilter + prompt + LLM 客户端（ureq）、范围解析、本地打分
├── platform/   rust-finder-platform  所有 AppKit / objc 调用收敛在这里
│   └── macos.rs      NSWorkspace 图标（RGBA8）、NSColor 系统强调色
│   └── examples/make_iconset.rs      图标流水线（遮罩 / 边距 / 缩放）
└── app/        rust-finder-app       GPUI 应用（二进制：RustFinder）
    ├── main.rs       入口、窗口、菜单与快捷键注册、退出 / 隐藏动作
    ├── explorer.rs   主视图：状态、异步加载、导航、选择、文件操作、拖放、三种视图、菜单、对话框
    ├── text_input.rs 单行 / 多行文本框（IME、选择、占位提示、裁切、光标跟随滚动）
    ├── selection.rs  选择集、锚点、光标（纯逻辑，有测试）
    ├── history.rs    前进 / 后退栈（纯逻辑，有测试）
    ├── icons.rs      图标缓存（按 文件夹 / 扩展名 / 路径 + 尺寸）
    ├── theme.rs      设计 token；系统外观 + 强调色
    ├── i18n.rs       语言切换、tr!(en, zh)、带参数的句子
    ├── config.rs     持久化配置 + 从旧应用名迁移
    └── menus.rs      原生菜单栏定义与键位绑定
```

**线程模型** —— UI 线程不碰文件系统、不碰网络：

- `cx.background_spawn(...)` 承担 `read_dir`、模糊搜索、索引构建、LLM 调用、图标渲染、文件夹计数；
- 结果通过 `Entity::update` 回到 UI；
- 每个异步操作都带 **generation 计数**，过期结果直接丢弃（快速导航、连续输入都不会串台）；
- 目录监听通过 channel 送到前台任务，150ms 防抖。

**渲染** —— 列表与网格都用虚拟化容器（`list`、`uniform_list`），一万项的目录也只排版可见行。图标按 2 倍渲染并缓存：列表 16px、网格 24–96px、检查器 64px。

**拖放** —— `DragPayload { paths }` 加一个小拖影视图；从访达拖入用 `ExternalPaths`，拖出用 `FileDragPaths`（原生文件拖拽）。放置目标通过 `drag_over` 高亮。

---

## 性能设计

| 关注点 | 做法 |
|---|---|
| 超大目录 | 列表 / 网格虚拟化；图标懒加载并去重（进行中集合）；检查器计数在后台计算并缓存 |
| 搜索 | `ignore` 并行遍历、尊重 `.gitignore`、跳过依赖 / 构建缓存（`node_modules`、`target`、`Pods`、`__pycache__`、`.cache`、`.next`、`.gradle`、`.turbo`、`.build`），结果有上限 |
| AI 搜索 | 700ms 防抖（每次停顿只调一次模型），索引有上限，过滤单趟扫描 + 有界排序 |
| 滚动 | 行高统一；滚动条由 `ListState` 推导；双指手势锁定单一轴向，嵌套滚动容器不会斜着一起动 |
| 重绘 | 状态变化才通知，不轮询；强调色缓存一秒 |

---

## 测试与代码质量

```bash
cargo test --workspace                                # 66 个测试
cargo clippy --workspace --all-targets -- -D warnings # 零警告
cargo fmt --all
```

覆盖要点：目录排序与隐藏文件、大小 / 日期格式化、权限字符串、每一种文件操作（冲突、拖进自身、源消失、目标不是目录）、模糊搜索（递归、隐藏文件、跳过缓存目录、上限、根目录不存在）、AI 过滤器解析、打分、文件夹范围解析、图标 key 规则、选择范围与切换、导航历史、i18n 复数与语言检测、配置读写与兼容解析。

---

## 已知限制

- 列宽（列表列、分栏列）固定，暂不可拖拽调整。
- 单窗口，没有标签页。
- 剪贴板是应用内的：Rust Finder 的 `⌘C` 访达看不到，反之亦然。
- 尚未实现空格 Quick Look 预览，也没有“打开方式”子菜单。
- AI 文件夹范围最多向上找 6 层，且按名称包含匹配。
- 应用是 ad-hoc 签名，首次打开需要手动“仍要打开”。
- LLM API Key 以明文存储在 `config.json`。

---

## 故障排查

| 现象 | 处理 |
|---|---|
| 提示“Rust Finder 已损坏 / 无法打开” | `xattr -dr com.apple.quarantine "/Applications/Rust Finder.app"` |
| 构建卡在 `xcrun metal` | 确认构建的是**本项目**（开启了 `runtime_shaders`），而不是裸的 `gpui` 依赖 |
| `cargo` 无法写入 registry | `export CARGO_HOME="$PWD/.cargo-home"` |
| 移到废纸篓没反应 | 首次调用会请求“控制 Finder”权限，请在弹窗里允许；通过沙箱终端启动应用也会被拦截 |
| AI 搜索报 `HTTP 401/404` | Key、Base URL 或模型不对。Base URL 应包含 `/v1`（或你的网关前缀），且**不要**带 `/chat/completions` |
| AI 搜索没有结果 | 打开调试模式：检查过滤器 JSON、文件夹范围，以及日志是否标注 `truncated` |

---

## 路线图

`v0.1`（M1–M6）：浏览、视图、文件操作、搜索、图标、拖放、打包。
`v0.3`：更名 Rust Finder、新图标、原生菜单栏、i18n、分栏视图、带文件夹范围的 AI 搜索、调试模式、可拖拽滚动条。

接下来：列宽可调 · 系统剪贴板互通 · Quick Look · 标签页 / 多窗口 · 批量重命名 · 压缩包支持。

实时进度与验收标准见 [PLAN.md](PLAN.md)。

---

## 许可

MIT
