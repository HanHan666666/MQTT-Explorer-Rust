# MQTT Explorer Rust

[English](README.md) | 简体中文

[![Latest Release](https://img.shields.io/github/v/release/HanHan666666/MQTT-Explorer-Rust?include_prereleases&label=release)](https://github.com/HanHan666666/MQTT-Explorer-Rust/releases/latest)
[![License: CC BY-ND 4.0](https://img.shields.io/badge/License-CC%20BY--ND%204.0-lightgrey.svg)](LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-blue.svg)](https://github.com/HanHan666666/MQTT-Explorer-Rust/releases/latest)

[在 Trendshift 查看项目](https://trendshift.io/repositories/437082)

[下载 Windows、macOS 或 Linux 版本](https://github.com/HanHan666666/MQTT-Explorer-Rust/releases/latest) · [打包与 Linux 兼容性（英文）](packaging/README.md)

**本项目使用 Rust 1:1 复刻原版 Electron [MQTT Explorer](https://github.com/thomasnordquist/MQTT-Explorer) 应用，致力于在摆脱 Electron / Chromium 运行开销的同时，努力还原 1:1 的经典用户体验。**

作为一个**从零独立编写的原生桌面 MQTT 客户端**（支持 Windows、macOS 与 Linux，兼容 MQTT 3.1.1 / 5.0），项目基于 Rust 与 [GPUI](https://gpui-kit.com/) 构建，完整还原了原版经典的紧凑双栏布局、右侧堆叠面板、连接管理弹窗、实时折线图与消息 Diff 对比，并结合异步 Rust 核心、有界内存缓存与 SQLite WAL 本地持久化进行了底层性能优化。

在 1:1 复刻原版核心能力的基础上，还额外新增了以下特性：
- **保持消息历史与工作区状态：** 基于本地 SQLite WAL 持久化归档消息历史，重启或断开连接后仍可离线浏览与检索历史记录；同时持久保存连接配置、订阅过滤器、已固定的图表配置/样式以及界面偏好设置。
- **压缩消息解压（支持 `LZ4`、`Gzip`、`Zstd`）：** 支持自动识别或通过 `Value → … → Decode as…` 手动选择 **LZ4**（Frame / Block）、**Gzip** 与 **Zstandard (`zstd`)** 解压，全面打通 Value 预览与差异对比、主题树与历史行摘要、实时图表采样以及 CSV / JSONL 导出（本地存储仍保留原始字节）。
- **调用外部工具打开与对比 Payload：** 点击 Value 面板中的 `↗`，即可用系统默认应用查看完整消息内容，或直接调用 VS Code、IntelliJ IDEA、Zed、WinMerge、Beyond Compare 等外部工具进行消息差异对比。
- **历史消息导出（支持 `CSV` 与 `JSONL`）：** 支持将主题历史消息一键导出为 **CSV** 或 **JSONL** 格式，并自动沿用当前的解压模式（`LZ4`、`Gzip`、`Zstd`）。
- **面向低内存嵌入式设备的 Compact 模式：** 专为树莓派（Raspberry Pi）等资源受限的 Linux 设备适配优化，在 `<= 2 GiB` 内存环境下自动将热缓存上限收敛至 16 MiB，确保小内存设备也能稳定流畅运行。

> [!NOTE]
> **当前状态：可用 Alpha 版本（Functional Alpha）。** 核心 Broker 连接、主题树浏览、Payload 解析与解压、实时折线图、消息发布与历史导出等功能均已实现并在 Windows 与无头 Linux（Xvfb）环境完成多轮验证；完整的三平台 v1 验收门禁仍在推进中。详见 [验证状态（英文）](docs/VALIDATION.md) 与 [参考布局对比（英文）](docs/design/reference-layout.md)。

---

## 界面截图

以下截图均直接截取自运行中的原生桌面端（使用本地测试与遥测样例数据）。点击任意图片可查看原图。

### 浅色与深色主工作区

![主题树、固定折线图以及 Gzip 压缩 JSON Payload 的差异对比](docs/design/images/readme-workspace.png)
*浅色模式工作区：左侧虚拟滚动主题树与内联预览、Gzip 解压后的 JSON 差异高亮对比、底部固定的实时传感器折线图。*

![深色模式工作区、多主题图表及发布面板 JSON 语法高亮](docs/design/images/charts-and-json-dark.png)
*深色模式工作区：多主题实时折线图、Topic 面包屑、Value 格式切换栏以及支持 JSON 语法高亮的 Publish 发布编辑器。*

### 核心功能一览

| 连接配置管理 | 经典右侧堆叠面板 |
| :---: | :---: |
| ![包含协议、TLS 开关与鉴权配置的连接编辑器](docs/design/images/readme-connection.png) | ![包含 Topic、Value、Publish 和 Stats 的堆叠面板及 Retained 徽标](docs/design/images/classic-sidebar.png) |
| 支持多连接配置文件、协议切换（`mqtt` / `ws`）、独立的 TLS 加密与证书校验开关，以及账号密码管理。 | 依次堆叠 `Topic`（含保留消息清除）、`Value`（含 `RETAINED` 徽标）、`Publish` 与 `Stats` 诊断面板。 |

| 历史消息与差异对比 | JSON 字段内联图表预览 |
| :---: | :---: |
| ![展开的历史消息列表、历史版本 Diff 对比以及 CSV/JSONL 导出按钮](docs/design/images/sidebar-history-diff.png) | ![悬停 JSON 数值字段触发小窗走势预览及一键固定到图表区](docs/design/images/chart-field-hover.png) |
| 选中任意历史消息即可自动暂停实时刷新并对比差异（`Latest vs. selected history`），支持导出 CSV / JSONL。 | 在 `Value` 面板悬停任意数值字段即可预览最近 48 条采样趋势，点击即可固定到下方图表面板。 |

| 图表卡片自定义菜单 | 原生应用菜单栏 |
| :---: | :---: |
| ![图表设置菜单：支持 Y/X 轴范围、插值曲线、尺寸与颜色设置](docs/design/images/chart-settings-menu.png) | ![原生桌面应用菜单栏（Application、Edit、View）及快捷键](docs/design/images/edit-menu.png) |
| 支持自定义 Y 轴范围、X 轴时间窗口、曲线插值方式、卡片尺寸、线条颜色、清空数据与上移排序。 | 提供原生 `Application`、`Edit`、`View` 菜单、平台快捷键以及 50%–200% 界面缩放。 |

---

## 为什么选择 Rust + GPUI 重写？

- **原生复刻经典体验，告别 Electron 开销：** 使用 GPU 加速的 `gpui-kit` 桌面框架还原 MQTT Explorer 标志性的 64 px 顶部工具栏、可拖拽 60/40 分栏、20 px 高密度虚拟主题树行、居中连接配置弹窗、300 px 持久设置抽屉，以及可折叠的 `Topic` / `Value` / `Publish` / `Stats` 堆叠面板。
- **异步与计算彻底脱离 UI 线程：** 网络收发（`tokio`）、主题前缀树索引、SQLite WAL 批量归档（`rusqlite`）与大负载解码解压均在后台工作线程执行，高频消息冲击下不卡顿界面输入与滚动。
- **有界运行内存：** 支持可配置热缓存上限（默认 256 MiB；在 `<= 2 GiB` 内存的 Linux 环境中自动启用 Compact 模式，热缓存收敛至 16 MiB），以及 500 行窗口化的虚拟列表加载。应用不限制本地历史归档大小，归档会随消息接收增长。其中 Linux 小内存模式专为树莓派等低内存设备优化，但由于作者没有树莓派设备，尚未在真机上实际运行过，欢迎社区开发者帮忙测试。
- **内存安全与清晰分层：** 采用安全 Rust 实现，将纯领域模型、MQTT 协议适配、会话调度、存储引擎与 GPUI 视图严格解耦。

---

## 已实现功能

- **连接与安全传输**
  - 同时支持 **MQTT 3.1.1** 与 **MQTT 5.0**，覆盖 **TCP**、**TLS**、**WebSocket (`ws`)** 与 **Secure WebSocket (`wss`)**。
  - 支持保存多个 Broker 配置并同时维护多个活跃会话；支持多窗口（`Ctrl+N` / `Cmd+N`）共享同一批连接会话与历史归档。
  - 支持自定义 CA 证书、双向 TLS 客户端证书与私钥、独立的 TLS 开关与证书校验开关、HTTP `CONNECT` 代理、遗嘱消息（Last Will，UTF-8 文本，最大 16 KiB），以及独立 QoS 的预设订阅过滤器（支持 MQTT 3.1.1 持久会话过滤器自动对账）。
  - 连接密码通过操作系统原生凭据库保存（`keyring`：Windows 凭据管理器、macOS 钥匙串、Linux Secret Service）。
- **主题树与实时检索**
  - 虚拟化主题树精确保留大小写、空层级和 Unicode 段落，支持行内最新 Payload 预览、非空主题数与子消息统计、以及可开关的新消息闪烁提示。
  - 支持对主题路径与最新 UTF-8 内容进行大小写不敏感的实时子串搜索（最多返回 500 个匹配主题并保留完整父级路径），支持一键暂停/恢复实时刷新。
- **Payload 解析、解压与 Diff 对比**
  - 支持 `Text (UTF-8)`、`Formatted JSON`、`Hex` 与 `Base64` 视图，内置 JSON / XML 语法高亮（最大 256 KiB）以及二进制内容的自动 Hex 回退。
  - 支持自动识别或通过 `Decode as...` 手动指定 **Gzip**、**Zstandard (`zstd`)**、**LZ4 Frame** 与 **LZ4 Block** 解压，且同时联动 Value 预览、主题树/历史行摘要、图表采样与导出。
  - 内置行级颜色 Diff（`<>`），自动对比最新与上一条消息，或将最新消息与选中的任意历史版本对比；支持一键复制主题路径/Payload 以及清除单个主题的 Broker Retained 消息。
- **实时可视化图表**
  - 自动识别 JSON 中的数值字段（含数字字符串、布尔值、`on`/`off` 与逗号小数）以及纯数值标量主题。
  - 鼠标悬停即可查看最近 48 条采样的小窗走势图，点击即可固定到图表面板（每个连接最多保存 64 个图表定义、同屏最多展示 12 张卡片、单卡读取最近 500 条采样），支持坐标轴范围、曲线插值、尺寸与配色调整。
- **消息发布与历史导出**
  - 支持 `raw`、`xml`、`json` 三种发布编辑器模式（支持一键格式化 JSON）、`UTF-8` / `Hex` / `Base64` 字节编码、本地文件导入（最大 16 MiB）、QoS 0/1/2、`retain` 标志、`Ctrl+Enter` / `Cmd+Enter` 快捷发布、MQTT 5 发布属性 JSON 编辑，以及单次运行期内的发送历史回填（最多 20 条）。
  - 支持分页加载的 **History** 历史记录列表，支持 **Export CSV** 与 **Export JSONL**（自动遵循当前解压模式，且绝不覆盖已有文件）。
- **辅助功能与交互细节**
  - 支持浅色/深色主题、多种时间显示格式（系统默认、`ISO 8601 (UTC)`、`UTC epoch` 等）、50%–200% 界面缩放、快捷键导航（`Ctrl+L`、`Ctrl+F`、`Ctrl+Shift+P`、`Ctrl+O`、`F6`/`Shift+F6`、`F10`）以及基于 AccessKit 的语义辅助树。

---

## 性能实测情况

仓库在 [`docs/benchmarks/`](docs/benchmarks/README.md) 与 [`local-verification-plan.md`](docs/validation/local-verification-plan.md) 中记录了多项可控环境单机实测数据（均为特定测试负载下的观测值，不代表全平台通用保证；与原版 Electron 客户端的同负载对比及 24 小时长期稳定性测试仍在推进中）：

| 测试项目 | 测试负载与环境 | 实测结果 | 详细报告 |
| --- | --- | --- | --- |
| **主题树引擎** | 100,000 个合成主题（`devices/00000`–`99999`），Windows Release `topic-bench` | 插入 `0.051 s`，`devices/+` 匹配 `0.012 s`，展开根节点 `0.0025 s` | [Windows 主题基准](docs/benchmarks/2026-11-16-windows-topics.md) |
| **SQLite 高频归档** | 8,000 msg/s × 180 s（128 主题、64 B、1 MiB 热缓存），Docker Linux Release 核心 | QoS 0 与 QoS 1 均完整落盘 **1,440,000 / 1,440,000** 条（`7,999.996 msg/s`），零丢包零缺失 | [8,000/s 归档测试](docs/benchmarks/2026-11-25-archive-8000-per-second.md) |
| **小内存模式（Compact）** | 512 MiB 容器限制，1,000 msg/s × 120 s（64 B，Release 核心） | 接收端峰值 RSS 从 **155.2 MiB 降至 24.2 MiB**（`-84%`），120,000 条消息重启校验全完整（纯界面 Xvfb 静默约 `225 MiB` RSS） | [小内存对比报告](docs/benchmarks/2026-11-26-compact-memory.md) |
| **百万历史主题树交互** | 100 万条历史归档 + 8,000 msg/s 实时流量，Docker Linux Xvfb | 分支展开 P95 **288.7 → 153.7 ms**，折叠 P95 **312.6 → 121.1 ms** | [百万消息主题树](docs/benchmarks/2026-11-25-million-message-topic-tree.md) |
| **选中主题到 Diff 渲染** | 24 个主题 × 240 条历史 UTF-8 消息（36 次采样），Docker Linux Xvfb | 中位延迟 **274.3 → 79.9 ms**，P95 **565.3 → 128.6 ms** | [主题切换延迟](docs/benchmarks/2026-11-25-topic-value-latency.md) |
| **Windows 原生桌面端** | Release 可执行文件（本地 Mosquitto 600 条 QoS 1 消息；热缓存启动） | 内存工作集 **115.8–117.6 MB**（前台均值 `0.53` 核 / 最小化 `0.04` 核）；空库启动至窗口可见中位数 **361 ms**（10 万条库 **592 ms**） | [本地验证清单](docs/validation/local-verification-plan.md) |

---

## 工作区架构

| Crate / 应用 | 核心职责 |
| --- | --- |
| `apps/desktop` | 桌面端入口程序，处理 CLI 参数（`--data-dir`、`--smoke-test`、`--version`、`--help`）、多窗口生命周期与退出刷盘 |
| `crates/ui-gpui` | GPUI Kit 界面层：虚拟主题树、堆叠检查面板、折线图、Diff 视图、发布编辑器、设置抽屉与 AccessKit 语义树 |
| `crates/app-core` | 应用层门面（命令/查询/事件），管理 Tokio 运行时、搜索、导出、内存/磁盘策略与系统钥匙串协同 |
| `crates/session-manager` | 按配置隔离的 Broker 会话 Actor、有界接收队列与字节许可、指数退避重连、发布回执追踪与订阅对账日志 |
| `crates/mqtt-adapter` | 统一适配 MQTT 3.1.1（`rumqttc-v4-next`）与 MQTT 5.0（`rumqttc-next`）、TLS、WebSocket、代理与遗嘱配置 |
| `crates/topic-engine` | 有界主题前缀树、段字符串驻留（Interner）、MQTT 通配符匹配（`+`、`#`、`$SYS`）及可见行索引 |
| `crates/message-store` | 内存热数据缓存、字节与元数据预算控制、待归档队列追踪与淘汰机制 |
| `crates/archive-sqlite` | SQLite WAL + BLOB 批量写入引擎、Schema v2 主题聚合计数与分页历史查询 |
| `crates/decoder` | 有界工作池解码器（`UTF-8`、基于 `serde-transcode` 的流式 `JSON`、`Hex`、`Base64`）及解压（`Gzip`、`Zstd`、`LZ4`） |
| `crates/domain` | 纯协议无关领域类型、ID、QoS、MQTT 5 属性与错误定义（不依赖 GPUI 或任何 I/O） |

---

## 环境准备

- **Rust `1.98.1`**（由 [`rust-toolchain.toml`](rust-toolchain.toml) 固定版本，含 `rustfmt` 与 `clippy`）。
- **Windows：** Visual Studio 2022 C++ 生成工具、Windows SDK 与 CMake。
- **macOS：** Xcode 命令行工具（Command Line Tools）。
- **Linux：** GPUI 所需的 X11/Wayland、字体、Vulkan/OpenGL 与 D-Bus 开发库（Ubuntu 24.04 完整依赖列表见 [`.github/workflows/ci.yml`](.github/workflows/ci.yml)）。

---

## 快速运行与开发验证

请在图形桌面会话中运行客户端。项目依赖版本已通过 [`Cargo.lock`](Cargo.lock) 锁定。

```bash
# 启动桌面客户端
cargo run --locked -p mqtt-explorer-rust

# 指定独立的数据目录（配置与本地历史隔离存放）
cargo run --locked -p mqtt-explorer-rust -- --data-dir ./local-data/dev

# 运行原生窗口启动与退出冒烟检查
cargo run --locked -p mqtt-explorer-rust -- --smoke-test --data-dir ./local-data/smoke
```

### 全工作区校验命令

Cargo 默认仅构建 `app-core`，检查或测试整个仓库时务必加上 `--workspace`：

```bash
cargo fmt --all -- --check
cargo check --locked --workspace
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets -- -D warnings
```

### 构建、图标与测试环境说明

- **Windows 控制台模式：** 默认 Windows Release 构建以 GUI 子系统启动，不弹出终端窗口；开发构建保留控制台，排查 Release 问题可使用 `cargo run --locked -p mqtt-explorer-rust --release --features console`。本地打包便携 ZIP 请参考 [Windows 打包说明](packaging/windows/README.md)。
- **Windows 应用图标：** 构建会嵌入仓库里的 `apps/desktop/resources/app.ico`；发布流程会逐字节核对安装器和便携版的图标资源。
- **本地可控 MQTT 测试环境：** 可使用 [本地测试夹具说明](scripts/mqtt-fixture/README.md) 启动仅绑定回环地址的 Mosquitto 容器（含 TCP、双向 TLS、WebSocket、WSS 与 HTTP `CONNECT` 代理）；生成的测试密钥请勿提交至版本库。
- **存储与隐私说明：** 本地消息历史、遗嘱文本、配置元数据及导出文件以明文落盘；连接密码托管于系统凭据库（跨平台钥匙串行为仍需完整平台实测）。可在 Stats 查看归档占用，按需在设置中清理历史。热缓存预算不等同于进程总 RSS 上限。详见 [应用核心说明](docs/core/app-core.md) 与 [配置说明](docs/core/config.md)。

---

## 项目文档导航（英文）

- [桌面端使用指南（UI Guide）](docs/UI.md) — 详细界面操作、快捷键、解压解码、图表与导出说明
- [架构规范（SPEC）](docs/SPEC.md) 与 [分阶段任务清单（TASKS）](docs/TASKS.md) — 目标架构与验收标准
- [架构决策记录（ADR）](docs/ADR/) — 技术选型背景与权衡记录
- [验证状态（VALIDATION）](docs/VALIDATION.md) 与 [本地验证清单](docs/validation/local-verification-plan.md) — 已完成的 Windows / Docker Linux Xvfb 测试及 EMQX 6.2.0、Mosquitto 2.0.22、ActiveMQ Classic 6.1.7 验证记录，以及待完成的 macOS、物理机 Linux/Wayland、原生长时间稳定性等门禁
- [参考布局对比](docs/design/reference-layout.md) — 与原版 MQTT Explorer 的布局对照与已知差异
- [核心模块文档](docs/core/app-core.md) 与 [基准测试记录](docs/benchmarks/README.md) — 各子系统契约与实测报告

---

## 开源协议与声明

本项目为独立实现，未复用原版 [MQTT Explorer](https://github.com/thomasnordquist/MQTT-Explorer) 的源代码。应用图标沿用经典版 v0.3.5 Windows 包的原图，来源和许可见[图标声明](apps/desktop/resources/ICON-NOTICE.txt)。原版 `master` 分支存在不同的许可证声明，详见[协议调研记录](docs/spikes/license.md)。

本项目自身的原创实现部分采用 **[CC BY-ND 4.0](LICENSE)** 协议授权（亦已在 [`Cargo.toml`](Cargo.toml) 中声明）。[`Cargo.toml`](Cargo.toml) 与 [`Cargo.lock`](Cargo.lock) 中的第三方 Rust 依赖各自保留其原始许可证，分发相关说明请参见 [第三方许可证声明指南](packaging/licenses/README.md)。
