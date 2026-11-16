# MQTT Explorer Next — Codex 可执行技术规格

> 文档状态：架构基线 / 待技术验证。已确认的产品范围是纯桌面客户端，目标平台为 Windows、macOS、Linux。本文中的框架和数据层选型是推荐决策；需要通过阶段 0 的技术验证后冻结版本。
> 

## 0. 决策摘要

### 已确认的产品范围

- 产品形态：纯桌面客户端，不提供 Web、浏览器部署或服务端模式。
- 桌面平台：Windows、macOS、Linux。
- 产品目标：比原 MQTT Explorer 更现代的 UI、更高的消息处理能力、更低且可控的内存占用。
- 重构方向：Rust Core + GPUI 桌面 UI；网络、数据存储和解码均在后台运行。

### 推荐技术决策

| 层次 | 推荐方案 | 决策说明 |
| --- | --- | --- |
| 桌面 UI | GPUI | Rust 原生桌面 UI，统一三平台代码 |
| UI 组件 | Longbridge GPUI Kit | 优先复用 Virtual List、Data Table、Dock、Editor 等组件 |
| 核心语言 | Rust | MQTT、Topic、消息缓存、解码和 UI 使用统一语言 |
| 异步运行时 | Tokio | 网络会话、消息处理、后台任务 |
| MQTT 3.1.1 | rumqttc-v4-next | 作为协议适配器候选 |
| MQTT 5.0 | rumqttc-next | 作为协议适配器候选 |
| 内存 Payload | bytes::Bytes | 共享字节数据，避免不必要复制 |
| Topic 索引 | 自定义 Trie + Segment Interner | 支持大量层级 Topic |
| 消息历史 | 内存热缓存 + SQLite 冷归档 | 内存超预算后异步落盘 |
| 本地配置 | SQLite | 连接、订阅、主题和应用设置 |
| 凭证 | OS Keychain | 密码和私钥口令不明文存入配置库 |
| 日志 | tracing | 结构化日志和性能诊断 |
| 发布 | Cargo + cargo-dist / cargo-packager | 三平台打包和发布 |

### 需要验证后才能冻结的事项

1. GPUI Kit 在三平台的构建、窗口、输入法、剪贴板、文件选择和无障碍行为。
2. rumqttc 两个协议版本适配器的 API、QoS 语义、手动 ACK、代理和 WebSocket 能力。
3. SQLite WAL + BLOB 批量归档在目标消息速率下的吞吐、写放大和磁盘占用。
4. 许可证问题解决前，不得直接复制、修改或重新分发原项目代码和资源。

## 1. 产品目标与边界

### 1.1 核心目标

- 连接和管理多个 MQTT Broker。
- 支持 MQTT 3.1.1 与 MQTT 5.0。
- 支持大量 Topic 的树形浏览、搜索、过滤和统计。
- 支持高频消息接收，消息到达不应导致 UI 卡顿或列表跳动。
- 支持完整 Payload 查看，不静默截断消息。
- 支持消息历史；内存压力下将旧消息归档到本地磁盘。
- 支持发布、订阅、取消订阅、Retained Message 和 MQTT 5 Properties。
- 通过全局内存预算、磁盘配额和历史保留策略避免资源无限增长。
- Windows、macOS、Linux 提供一致的核心功能和尽可能一致的交互体验。

### 1.2 非目标

第一版不做：

- Web 版、浏览器运行时、服务端多用户部署。
- 云端账号、云同步和远程消息代理。
- MQTT Broker 服务端功能。
- 内置时序数据库或长期业务数据平台。
- 任意复杂协议的自动反序列化。
- 在 UI 线程执行 MQTT 网络 I/O、磁盘 I/O 或大 Payload 解码。

### 1.3 功能范围

| 功能域 | 第一版要求 |
| --- | --- |
| Broker 管理 | 多连接配置、连接/断开、状态、重连 |
| 协议 | MQTT 3.1.1、MQTT 5.0 |
| 传输 | TCP、TLS、WebSocket、Secure WebSocket |
| 认证 | Username/Password、客户端证书、私有 CA |
| 订阅 | 单条/多条订阅、QoS、取消订阅、通配符 |
| 发布 | Topic、Payload、QoS、Retain、MQTT 5 Properties |
| Topic | 树形展示、搜索、过滤、消息计数、最后更新时间 |
| 消息 | 实时列表、历史分页、排序、筛选、复制和导出 |
| Payload | Raw、UTF-8、JSON、Hex、Base64 |
| 存储 | 内存热缓存、SQLite 冷归档、磁盘配额和淘汰 |
| 可观测性 | 收发速率、丢弃计数、队列积压、内存和磁盘使用量 |
| 安全 | 凭证进入系统密钥库；日志不得记录密码和完整 Payload |

## 2. 总体架构

采用分层架构：Presentation → Application → Domain / Infrastructure。UI 只能通过应用层 Commands、Queries、Events 访问核心数据，不直接持有 MQTT 客户端或存储连接。

```mermaid
flowchart TB
    subgraph UI["GPUI Presentation"]
        A["Main Window"]
        B["Connection Sidebar"]
        C["Virtual Topic Tree"]
        D["Virtual Message Table"]
        E["Payload Inspector"]
        F["Publish Composer"]
    end

    subgraph APP["Application Layer"]
        G["App Controller / Facade"]
        H["Session Manager"]
        I["UI Delta Coalescer"]
    end

    subgraph CORE["Rust Core"]
        J["MQTT Session Actors"]
        K["Bounded Ingestion"]
        L["Topic Trie"]
        M["Message Repository"]
        N["Memory Budget Manager"]
        O["Payload Decoder"]
    end

    subgraph STORAGE["Local Storage"]
        P["Hot Memory Cache"]
        Q["SQLite WAL Archive"]
        R["SQLite Config DB"]
        S["OS Keychain"]
    end

    A --> G
    B --> G
    C --> G
    D --> G
    E --> G
    F --> G
    G --> H
    H --> J
    J --> K
    K --> L
    K --> M
    M --> P
    N --> P
    N --> Q
    M --> Q
    M --> O
    L --> I
    M --> I
    I --> A
    G --> R
    G --> S
```

### 2.1 关键原则

1. MQTT 网络 EventLoop 不运行在 GPUI 主线程。
2. SQLite 读写不运行在 GPUI 主线程，也不阻塞 Tokio 工作线程。
3. 每个 Broker Session 有独立生命周期和命令通道。
4. 消息接收速率与 UI 刷新速率解耦。
5. UI 只拿轻量元数据和稳定 ID；Payload 按需读取。
6. 所有队列必须有界，所有缓存必须有预算。
7. 消息从内存迁移到磁盘时，只有在归档成功提交后才能释放原始内存 Payload。
8. 任何丢弃、归档失败、磁盘配额淘汰都必须可观测，不能静默发生。

### 2.2 运行时模型

- GPUI 主线程：窗口、焦点、输入、绘制和 UI 状态。
- Tokio 多线程 Runtime：Broker Session、网络 I/O、消息路由和后台异步任务。
- SQLite Writer：专用阻塞线程，批量事务写入。
- SQLite Reader：受并发限制的阻塞读取任务或只读连接池。
- Decoder Workers：有界后台任务池；JSON 格式化、Hex 转换等不在 UI 线程执行。

禁止为每条 MQTT 消息创建一个独立 Tokio Task。消息应通过有界 Channel 批量流转。

## 3. 消息存储：内存热缓存 + 磁盘冷归档

这是本项目的核心设计。内存预算只约束热 Payload，不等于整个进程 RSS 上限。

### 3.1 两级存储

| 层 | 存储内容 | 初始预算 | 访问方式 |
| --- | --- | --- | --- |
| Hot | 最近消息的完整 Payload、活跃数据 | 256 MiB | 内存直接访问 |
| Cold | 较旧消息的完整 Payload 和归档元数据 | 2 GiB | SQLite 异步分页读取 |
| Metadata | Topic、时间、QoS、长度、状态等 | 独立受控 | 内存索引 + SQLite |

预算均可配置。256 MiB 和 2 GiB 是首轮默认建议值，必须通过压力测试校准。

### 3.2 消息写入和迁移流程

1. MQTT Session 收到 Publish，取得原始 Payload 字节。
2. 创建 MessageId 和轻量 MessageMeta。
3. 在 Hot Store 中登记 Payload，并更新 Topic 索引。
4. Memory Budget Manager 检查全局热缓存预算。
5. 达到软阈值时，将最旧且未被固定使用的 Payload 标记为 PendingArchive。
6. 将待归档记录送入有界 Archive Queue。
7. SQLite Writer 将多条消息放进同一事务，批量写入元数据和原始 BLOB。
8. 事务提交成功后，将 Payload 状态更新为 Archived，并释放内存中的 Bytes。
9. 用户查看旧消息时，按 MessageId 异步读取 Payload；只将当前查看内容放入一个有界 Read Cache。
10. Read Cache 超预算时，按 LRU 释放读取结果；磁盘归档仍保留。

### 3.3 大 Payload 策略

- 默认最大入站 Payload 建议 16 MiB，可配置。
- 超过 Hot Cache 单条阈值的消息直接进入归档队列，不长期占用热缓存。
- 不允许静默截断 Payload。
- 超过用户配置的硬性入站上限时，明确提示消息被拒绝，并记录长度、Topic 和错误原因。
- UI 预览可以只显示前若干字节，但必须显示“预览已截断”和原始完整长度；预览截断不等于存储截断。
- 原始 Payload 始终以 bytes 保存；UTF-8、JSON、Hex、Base64 均按需生成。

### 3.4 磁盘配额和保留策略

建议默认：

- 全局归档配额：2 GiB。
- 支持按时间、总字节数和消息数量设置保留上限。
- 配额达到 80% 时显示提示，达到 95% 时显示强提示。
- 达到上限后，按最旧归档记录优先淘汰。
- 淘汰 Payload 后保留有限期的元数据或 Tombstone，让 UI 明确显示“Payload 已因保留策略过期”。
- 支持用户清空单个 Broker 的历史和全部历史。
- 默认不压缩 Payload；压缩作为后续可选优化，避免第一版增加 CPU 开销和复杂度。

### 3.5 SQLite 实现建议

第一版优先使用 SQLite WAL + BLOB 批量写入，避免一开始自研 Segment 文件格式、索引恢复和 Compaction。

建议参数：

- WAL 模式。
- 单 Writer，多个受限 Reader。
- 每批 100–500 条，或 50 ms，或达到 4 MiB 时提交，三者先到者触发。
- 默认 durability 可采用 WAL + synchronous=NORMAL；如果用户选择更强的断电持久性，再评估 FULL 模式。
- 定期 checkpoint；在空闲期执行清理和空间整理。
- 归档写入失败时保留待写数据，不得先释放 Hot Payload。
- 监控 DB 文件、WAL 文件和剩余磁盘空间；不能只统计 Payload 逻辑字节数。

如果 SQLite BLOB 在目标吞吐量下成为瓶颈，再通过 PayloadArchive 接口替换为 Append-only Segment Store + SQLite Metadata Index。第一版不要同时实现两套存储。

### 3.6 磁盘异常和背压

- Archive Queue 必须同时限制条数和 Payload 总字节数。
- 队列满时不能继续无限堆积内存；应暂停消费或施加网络背压。
- 需要验证 MQTT 客户端对 QoS 1/2 手动 ACK、ACK 时机和 EventLoop 暂停的具体语义。
- QoS 0 没有协议级重传保证；若断连或过载导致消息丢失，必须通过统计和状态提示告知用户。
- 磁盘满、权限错误、数据库损坏时，进入可见的 Storage Degraded 状态。
- 归档失败时不能声称消息已持久化；保留有限的紧急内存空间，并提供恢复、重试和清理操作。
- 应用正常退出时，尝试在限定时间内 flush 归档队列；超时则提示尚未持久化的消息数量。

### 3.7 数据结构建议

```rust
struct MessageMeta {
    id: MessageId,
    connection_id: ConnectionId,
    topic_id: TopicId,
    received_at: SystemTime,
    qos: QoS,
    retain: bool,
    dup: bool,
    payload_len: u64,
    properties: Option<PublishProperties>,
    payload_state: PayloadState,
}

enum PayloadState {
    Hot,
    PendingArchive,
    Archived,
    Unavailable(ArchiveUnavailableReason),
}

struct HotPayload {
    bytes: bytes::Bytes,
    last_access: Instant,
}
```

MessageId 使用 UUID/ULID 等跨重启唯一 ID，避免进程异常退出后重用未归档消息的序号。运行时 TopicId 可以是带 generation 的稳定 ID；归档时使用数据库持久 Topic ID。

### 3.8 SQLite 表结构草案

```sql
CREATE TABLE profiles (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    protocol_version TEXT NOT NULL,
    created_at_ns INTEGER NOT NULL
);

CREATE TABLE topics (
    id INTEGER PRIMARY KEY,
    profile_id TEXT NOT NULL,
    topic TEXT NOT NULL,
    first_seen_ns INTEGER NOT NULL,
    last_seen_ns INTEGER NOT NULL,
    message_count INTEGER NOT NULL DEFAULT 0,
    UNIQUE(profile_id, topic)
);

CREATE TABLE archived_messages (
    id TEXT PRIMARY KEY,
    profile_id TEXT NOT NULL,
    topic_id INTEGER NOT NULL,
    received_at_ns INTEGER NOT NULL,
    qos INTEGER NOT NULL,
    retain INTEGER NOT NULL,
    dup INTEGER NOT NULL,
    payload_len INTEGER NOT NULL,
    properties_json TEXT,
    payload BLOB NOT NULL,
    FOREIGN KEY(profile_id) REFERENCES profiles(id),
    FOREIGN KEY(topic_id) REFERENCES topics(id)
);

CREATE INDEX idx_archived_topic_time
ON archived_messages(profile_id, topic_id, received_at_ns DESC, id DESC);
```

实际迁移需要补充外键策略、索引验证、schema version、retention metadata 和事务边界。不要在每条消息写入时重复写完整 Topic 字符串；先在 topics 表中做去重，再通过 topic_id 关联。

## 4. Topic Engine

### 4.1 数据结构

使用 Trie 表示 Topic 层级，使用 Segment Interner 复用相同层级字符串。

```rust
struct TopicNode {
    id: TopicId,
    parent: Option<TopicId>,
    segment: SegmentId,
    children: HashMap<SegmentId, TopicId>,
    latest_message_id: Option<MessageId>,
    message_count: u64,
    last_updated: Instant,
}
```

TopicNode 不持有完整历史消息对象。消息历史通过 MessageRepository 按 TopicId 分页查询。

### 4.2 规则

- Topic 名称大小写敏感。
- 保留空层级，例如 a//b、/a、a/。
- 发布 Topic 与订阅 Filter 必须区分。
- 
    - 和 # 仅在订阅 Filter 中按 MQTT 规则解释，不能当成普通发布 Topic 的层级。
- 正确处理 $SYS 和其他$  开头 Topic 的通配符匹配规则。
- 不对 Topic 做 trim、大小写转换或路径规范化。
- Topic 树节点使用稳定 ID，UI 不持有节点引用或内存地址。
- 删除空节点应采用延迟清理，并考虑展开状态和消息历史是否仍引用该节点。

### 4.3 UI 可见节点索引

Topic Trie 是业务数据结构；UI 展开状态独立维护。

Topic Trie → Expanded Node Set → Visible Row Index → Virtual List → GPUI。

展开或折叠只更新 Visible Row Index，不重建整棵 Trie。滚动时只渲染可见范围和少量 overscan 行。

## 5. MQTT Session 与消息管线

### 5.1 Session Actor

每个 Broker 由一个 Session Actor 管理：

- Connect / Disconnect。
- EventLoop 生命周期。
- Subscribe / Unsubscribe。
- Publish。
- Reconnect Backoff。
- 连接状态、错误和统计。
- Session 级 CancellationToken。
- 接收消息并发送到有界 Ingestion Channel。

### 5.2 命令和事件

```rust
enum SessionCommand {
    Connect,
    Disconnect,
    Subscribe { filter: String, qos: QoS },
    Unsubscribe { filter: String },
    Publish { message: OutgoingPublish },
}

enum SessionEvent {
    StateChanged(ConnectionState),
    PublishReceived(ReceivedPublish),
    SubscribeAck(SubscribeResult),
    UnsubscribeAck(UnsubscribeResult),
    Error(SessionError),
    Stats(SessionStats),
}
```

命令通道和事件通道均有界。不能为每条消息创建无界任务。

### 5.3 消息处理管线

MQTT EventLoop → Bounded Ingestion → Message Processor → Topic Index + Message Store → UI Delta Aggregator → GPUI。

- MQTT 消息接收和存储不等待 UI 重绘。
- UI Delta 只传递变更 ID、计数和轻量元数据，不传递完整 Payload。
- 建议 UI 更新窗口初始为 16–33 ms，最终按实际帧率和负载调整。
- 消息列表应支持暂停自动滚动；用户正在查看历史时，新消息不能导致选中行或滚动锚点跳动。
- 处理顺序应在单个 Session 内保持一致；不同 Broker 之间不要求全局顺序。

### 5.4 MQTT 客户端适配

候选依赖：

- MQTT 5：rumqttc-next，当前文档示例版本 0.34.0。
- MQTT 3.1.1：rumqttc-v4-next，当前文档示例版本 0.34.0。

Cargo 中使用依赖别名隔离两套客户端，适配层向上暴露统一的内部接口。必须通过 spike 验证两个 package 能否在同一个 workspace 中无冲突编译，并验证 API、TLS、WebSocket、代理、手动 ACK 和 QoS 行为。

不要让业务层直接依赖 rumqttc 的类型。适配层把外部类型转换为 Domain 类型。

## 6. 应用层接口

应用层向 UI 提供 Commands、Queries 和 Events。UI 不直接调用底层 MQTT Client、SQLite Connection 或 Topic Trie。

### 6.1 Commands

- create_connection(profile)
- update_connection(profile)
- delete_connection(connection_id)
- connect(connection_id)
- disconnect(connection_id)
- subscribe(connection_id, filter, qos)
- unsubscribe(connection_id, filter)
- publish(connection_id, outgoing_publish)
- clear_history(connection_id)
- update_storage_policy(policy)
- retry_archive()
- export_messages(query, format)

### 6.2 Queries

- list_connections()
- get_connection_state(connection_id)
- query_topics(connection_id, filter, page)
- get_topic_detail(topic_id)
- query_messages(topic_id, cursor, limit)
- get_message_meta(message_id)
- load_payload(message_id)
- get_runtime_stats()
- get_storage_stats()

### 6.3 Events

- ConnectionStateChanged
- TopicAdded / TopicUpdated
- MessageBatchArrived
- MessageArchived
- MessageArchiveFailed
- PayloadEvicted
- StorageQuotaWarning
- StorageDegraded
- IngestionBackpressure
- MessageDropped
- RuntimeStatsUpdated

### 6.4 关键接口伪代码

```rust
trait MessageRepository {
    async fn query_page(
        &self,
        topic_id: TopicId,
        cursor: Option<MessageCursor>,
        limit: usize,
    ) -> Result<MessagePage>;

    async fn load_payload(
        &self,
        message_id: MessageId,
    ) -> Result<PayloadReadResult>;

    async fn clear_history(
        &self,
        connection_id: ConnectionId,
    ) -> Result<()>;
}

trait PayloadArchive {
    async fn append_batch(
        &self,
        batch: Vec<ArchiveRecord>,
    ) -> Result<Vec<ArchiveReceipt>>;

    async fn read_payload(
        &self,
        message_id: MessageId,
    ) -> Result<bytes::Bytes>;

    async fn prune(
        &self,
        policy: RetentionPolicy,
    ) -> Result<PruneStats>;
}
```

接口是架构约定，不是可以未经验证直接编译的最终代码。Codex 实施时应先确定错误类型、Send/Sync 边界和异步 Trait 的具体实现方式。

## 7. Cargo Workspace

建议目录：

```
mqtt-explorer-next/
├── Cargo.toml
├── Cargo.lock
├── rust-toolchain.toml
├── apps/
│   └── desktop/
│       ├── Cargo.toml
│       └── src/
│           ├── main.rs
│           ├── bootstrap.rs
│           └── app.rs
├── crates/
│   ├── domain/
│   ├── mqtt-adapter/
│   ├── session-manager/
│   ├── topic-engine/
│   ├── message-store/
│   ├── archive-sqlite/
│   ├── decoder/
│   ├── app-core/
│   ├── ui-gpui/
│   └── testkit/
├── benches/
│   ├── topic_engine.rs
│   ├── message_ingestion.rs
│   └── archive_throughput.rs
├── assets/
│   ├── icons/
│   ├── fonts/
│   └── themes/
├── packaging/
│   ├── windows/
│   ├── macos/
│   └── linux/
└── docs/
    ├── SPEC.md
    ├── TASKS.md
    ├── ADR/
    └── benchmarks/
```

### 7.1 Workspace Cargo.toml 草案

```toml
[workspace]
resolver = "2"
members = [
  "apps/desktop",
  "crates/domain",
  "crates/mqtt-adapter",
  "crates/session-manager",
  "crates/topic-engine",
  "crates/message-store",
  "crates/archive-sqlite",
  "crates/decoder",
  "crates/app-core",
  "crates/ui-gpui",
  "crates/testkit",
]

[workspace.package]
edition = "2024"

[workspace.dependencies]
tokio = { version = "1", features = ["rt-multi-thread", "macros", "sync", "time", "net", "fs", "signal"] }
tokio-util = "0.7"
bytes = "1"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
thiserror = "2"
anyhow = "1"
async-trait = "0.1"
tracing = "0.1"
tracing-subscriber = "0.3"
uuid = { version = "1", features = ["v4", "serde"] }
slotmap = "1"
rusqlite = { version = "0.3", features = ["bundled"] }
keyring = "3"
directories = "6"

# MQTT 5 and MQTT 3.1.1 are aliased to avoid leaking either client API.
mqtt5 = { package = "rumqttc-next", version = "0.34" }
mqtt311 = { package = "rumqttc-v4-next", version = "0.34" }

# Use the published GPUI Kit release selected during the platform spike.
# Pin the exact compatible release in Cargo.lock; do not track Git main.
gpui-kit = "REPLACE_WITH_VERIFIED_RELEASE"

[profile.release]
strip = "symbols"
lto = "thin"
codegen-units = 1
```

上面 GPUI Kit 版本占位符必须在阶段 0 根据 [crates.io](http://crates.io) 已发布版本和三平台构建结果替换，不能原样提交。Rust toolchain 应固定为 GPUI Kit 对应 CI 验证的具体 stable 版本，并提交 Cargo.lock。

### 7.2 Crate 职责

| Crate | 负责内容 | 禁止依赖 |
| --- | --- | --- |
| domain | ID、Topic、Message、QoS、业务错误 | GPUI、SQLite、MQTT Client |
| mqtt-adapter | rumqttc 适配、协议和 TLS | GPUI |
| session-manager | Broker Actor、重连、会话状态 | UI 组件 |
| topic-engine | Trie、Topic Interner、过滤 | GPUI、SQLite |
| message-store | Hot Store、索引、内存预算、淘汰 | GPUI |
| archive-sqlite | SQLite schema、批量归档、分页读取 | GPUI |
| decoder | UTF-8、JSON、Hex、Base64 | GPUI |
| app-core | Commands、Queries、Events、Facade | GPUI 组件 |
| ui-gpui | 窗口、视图、组件、主题、UI State | MQTT Client 具体类型 |
| testkit | Mock Broker、消息生成器、Fixtures | 生产 UI |

## 8. UI 信息架构与交互

### 8.1 主窗口

采用 IDE 风格的可调整布局：

- 左侧：连接列表和 Topic Tree。
- 中间：当前 Topic 的 Message Table。
- 右侧：Payload Inspector。
- 底部：可折叠统计与连接日志面板。
- 顶部：连接状态、搜索、发布入口和工作区操作。

### 8.2 核心组件

| 组件 | 主要要求 |
| --- | --- |
| ConnectionSidebar | 多 Broker、连接状态、快速切换 |
| ConnectionEditor | 协议、地址、认证、TLS、代理 |
| TopicTree | 虚拟滚动、展开状态独立、搜索过滤 |
| MessageTable | 虚拟滚动、时间、QoS、Retain、长度 |
| PayloadInspector | Raw、Text、JSON、Hex、Base64 |
| PublishComposer | Topic、Payload、QoS、Retain、Properties |
| SubscriptionManager | Filter、QoS、订阅状态 |
| StatisticsPanel | 消息速率、字节速率、队列、内存、磁盘 |
| Settings | 缓存预算、归档配额、主题、快捷键 |

### 8.3 虚拟化要求

- 100,000 个 Topic 不得创建 100,000 个 GPUI UI 节点。
- 只渲染可见行和有限 overscan。
- Message Table 使用同样的虚拟列表策略。
- 选中项、展开状态和滚动锚点使用稳定 ID。
- 后台新消息到达不能改变用户正在查看的历史位置。
- 大列表搜索、排序和过滤不得在 GPUI 主线程扫描全部数据。
- 从磁盘读取 Payload 时显示加载状态；切换选中项后，过期异步结果不得覆盖当前选择。

## 9. 配置、凭证和数据目录

### 9.1 配置持久化

SQLite 保存：

- Broker Profile 元数据。
- 协议版本、主机、端口和非敏感连接选项。
- 订阅配置。
- UI 布局、主题和快捷键。
- 历史归档策略。
- 数据库 schema version。

### 9.2 凭证安全

- 密码、Token、私钥口令存储在 Windows Credential Manager、macOS Keychain、Linux Secret Service 等系统凭证库。
- SQLite 只保存 Keychain 引用，不保存明文密码。
- 日志不得记录密码、Token、完整证书私钥或完整 Payload。
- 第一版 SQLite 历史库默认是本地明文数据；应在设置和文档中说明。消息 Payload 可能包含敏感业务数据，后续可评估加密归档。
- 用户选择的证书文件路径与凭证分别管理；证书文件不应未经同意复制到应用目录。

### 9.3 数据目录

使用系统标准应用数据目录。配置库与历史归档分开管理，允许用户查看、清理或更改历史归档位置。卸载应用时是否保留用户数据应有明确提示。

## 10. 性能目标与基准

所有目标均为首轮工程验收目标，不是未经测量的性能承诺。必须在同一机器、同一 Broker、同一消息负载下对比原版和新版本。

### 10.1 测试矩阵

| 维度 | 场景 |
| --- | --- |
| Topic | 1K / 10K / 30K / 100K |
| 消息速率 | 1K / 10K / 50K 条每秒（分级测试） |
| Payload | 100 B / 1 KiB / 10 KiB / 100 KiB / 1 MiB / 16 MiB |
| Broker | 1 / 5 / 10 |
| 历史 | 1 万 / 10 万 / 100 万条 |
| UI | 折叠、单分支展开、全部展开、搜索、快速切换 |
| 存储 | 仅内存、内存溢出归档、磁盘配额淘汰 |
| 时长 | 15 分钟 / 1 小时 / 24 小时 |

### 10.2 观测指标

- Process RSS / Working Set。
- Hot Payload Bytes。
- Metadata Index Bytes。
- Archive DB 与 WAL 实际占用。
- Ingestion Queue 条数和字节数。
- Archive Queue 条数和字节数。
- 接收消息速率和字节速率。
- 归档写入吞吐量、批次大小和提交延迟。
- 消息从接收到可见的 P50/P95 延迟。
- 热 Payload 加载和冷 Payload 加载的 P50/P95 延迟。
- UI 帧时间 P50/P95/P99。
- 丢弃消息数量、归档失败数量、配额淘汰数量。

### 10.3 首轮目标

- Hot Payload 默认预算 256 MiB，超预算必须触发迁移或明确淘汰策略。
- Archive 默认配额 2 GiB，不能无限增长。
- 100,000 Topic 的树形数据能够加载和搜索；UI 只创建可见行。
- 10,000 条/秒作为持续接收目标进行压力测试；分别测试不同 Payload 大小和磁盘归档开启/关闭的情况。
- 50,000 条/秒只作为短时峰值探索，不作为第一版发布承诺。
- UI 60 FPS 的单帧预算为 16.7 ms；消息批量更新不得阻塞输入和滚动。
- 热 Payload 打开应即时完成；冷 Payload 异步加载，并显示加载状态。
- 运行 1 小时后内存应稳定在预算范围内，不得随消息总量线性增长。
- 24 小时测试中记录内存、磁盘、队列和消息丢弃曲线。

### 10.4 与原版对比

建立统一 benchmark harness，至少对比：

1. 相同 Topic 数量下的空闲内存。
2. 相同消息速率和 Payload 下的 RSS。
3. 相同历史条数下的内存与磁盘占用。
4. Topic Tree 展开、搜索和滚动延迟。
5. 消息接收至 UI 显示的 P95 延迟。
6. 持续运行后的内存增长斜率。

不能只用“打开后占用更低”判断成功；必须区分空闲基线、稳定负载、峰值和归档状态。

## 11. 测试策略与验收用例

### 11.1 Domain / Topic 单元测试

- 普通层级、空层级、前导斜杠、尾随斜杠。
- 大小写敏感。
- Unicode Topic。
- $SYS 和$  开头 Topic。
- +、# 订阅过滤器语义。
- 大量相同前缀 Topic 的 Interner 复用。
- Topic 节点增删、稳定 ID 和延迟清理。

### 11.2 Message Store / Archive 测试

- 二进制 Payload 包含 0x00、无效 UTF-8 和任意字节。
- 100 KiB、1 MiB、16 MiB 和超过配置上限的 Payload。
- Hot Budget 溢出后旧消息成功归档。
- 归档事务提交前不得释放原始 Bytes。
- 归档后读取结果与原始 Payload 完全一致（长度和 Hash）。
- 应用重启后可以分页读取已归档历史。
- Archive Queue 满时不会无限增长。
- 磁盘配额达到上限后按策略淘汰最旧记录。
- DB / WAL 占用监控和 checkpoint。
- 模拟磁盘满、权限错误、数据库损坏和写入中断。
- 归档失败必须保留明确状态和计数。
- 用户清空历史后，索引、数据和文件占用一致。

### 11.3 MQTT 集成测试

使用 Mosquitto 作为基础测试 Broker，并增加 EMQX 等 Broker 的兼容性测试。

- MQTT 3.1.1 / MQTT 5.0。
- QoS 0 / 1 / 2。
- Retained Message。
- Will Message。
- Clean Start / Session Expiry。
- 多 Filter 订阅和取消订阅。
- TLS、自定义 CA、客户端证书。
- WebSocket / Secure WebSocket。
- 断网、Broker 重启和自动重连。
- 大 Payload、突发消息和慢磁盘场景。
- 多 Broker 并行连接。

### 11.4 UI 集成测试

- 100,000 Topic 的可见行数受视口限制。
- 展开、折叠和搜索不重建全量 UI。
- 高频消息到达时滚动锚点不跳动。
- 用户选择历史消息时新消息不抢焦点。
- 冷 Payload 加载期间切换消息，不允许旧结果覆盖新选择。
- 主题、窗口大小和布局恢复。
- 键盘操作、焦点、剪贴板和无障碍基础测试。

### 11.5 发布验收

- Windows、macOS、Linux CI 构建通过。
- Windows 安装、卸载和升级。
- macOS Intel / Apple Silicon（如果目标支持）签名和公证。
- Linux X11 / Wayland 基础测试。
- 无明文凭证、无 Payload 泄漏到日志。
- 正常退出能够 flush 归档队列。
- 异常退出后数据库可恢复，已提交历史可读取。

## 12. 分阶段实施任务

每个阶段单独提交代码和测试，不允许一次性生成全部系统。

### Phase -1 — 仓库与文档引导（首次执行必须先完成）

当前只有本 Notion 技术规格，项目仓库中的 `docs/SPEC.md`、`docs/TASKS.md` 和 `docs/ADR/` 尚不存在。Codex 不得假设这些文件已经创建，也不得把 Notion 页面链接当成本地文件路径。

- [ ]  确认目标 Git 仓库及工作目录；若仓库尚未初始化，先创建 Git 仓库。
- [ ]  将本 Notion 页面作为初始架构基线。若 Codex 没有 Notion 读取权限，由项目维护者先将本页面导出/复制到工作目录，作为生成文档的输入；不得凭空补写缺失内容。
- [ ]  创建 `docs/SPEC.md`，整理本 Notion 文档的产品目标、架构、模块接口、存储设计、性能目标、测试策略和验收标准。
- [ ]  创建 `docs/TASKS.md`，将 Phase -1 至 Phase 7 的任务和验收条件整理为可勾选清单；初始状态全部未完成。
- [ ]  创建 `docs/ADR/ADR-0001-ui-framework.md` 至 `ADR-0007-packaging.md`，分别记录第 14 节的七项决策、背景、备选方案、当前结论和验证状态。尚未验证的决策标记为 Proposed，不得标记为 Accepted。
- [ ]  创建 `docs/README.md`，说明文档目录、阅读顺序和维护规则。
- [ ]  检查 SPEC、TASKS、ADR 之间的链接、术语、依赖版本和阶段编号一致。
- [ ]  将文档初始化作为独立提交，例如 `docs: bootstrap project specification and ADRs`。

文档权威规则：首次初始化前，本 Notion 页面是架构基线；文档文件创建并提交后，仓库中的 `docs/SPEC.md`、`docs/TASKS.md` 和 ADR 是 Codex 实施时的直接依据。架构决策发生变化时，必须同步更新 SPEC 和对应 ADR；Notion 页面作为项目设计记录，需同步更新以避免长期分叉。

完成条件：上述 Markdown 文件均真实存在于仓库、内容来自本 Notion 基线、已提交 Git，Codex 能够从本地工作目录读取。完成前不得开始 Phase 0 的代码实现。

### Phase 0 — 技术验证与法律检查

- [ ]  核查原项目许可证冲突。
- [ ]  建立 GPUI Kit 最小桌面程序。
- [ ]  Windows、macOS、Linux 分别编译和启动。
- [ ]  验证虚拟列表和 Data Table。
- [ ]  验证 MQTT 3.1.1 / 5.0 两套客户端适配。
- [ ]  验证 TLS、WebSocket、代理。
- [ ]  验证手动 ACK / QoS 和 EventLoop 背压行为。
- [ ]  建立原版性能基准。
- [ ]  建立 SQLite WAL + BLOB 写入基准。

完成条件：关键技术在三个桌面平台可用；风险和依赖版本记录在 ADR；不满足时调整选型，不进入大规模开发。

### Phase 1 — Workspace 与 CI

- [ ]  建立 Cargo Workspace。
- [ ]  固定 Rust toolchain 和依赖锁文件。
- [ ]  建立 crates 依赖方向。
- [ ]  配置 fmt、clippy、test CI。
- [ ]  配置 Windows / macOS / Linux 构建。
- [ ]  建立统一错误和 tracing 规范。
- [ ]  Phase -1 已完成并提交文档初始化；本阶段只在技术验证结果改变架构时更新 SPEC 和对应 ADR。

完成条件：空壳应用三平台可构建、启动、运行测试。

### Phase 2 — Domain 与 Topic Engine

- [ ]  定义 ConnectionId、TopicId、MessageId。
- [ ]  定义 QoS、Publish、Properties 和错误类型。
- [ ]  实现 Segment Interner。
- [ ]  实现 Topic Trie。
- [ ]  实现 Topic Filter 匹配规则。
- [ ]  实现 Topic 查询、过滤和可见行索引。
- [ ]  编写属性测试和大规模 Topic 基准。

完成条件：100K Topic 单元测试通过；核心操作不依赖 GPUI。

### Phase 3 — MQTT Adapter 与 Session Manager

- [ ]  实现 MQTT 3.1.1 Adapter。
- [ ]  实现 MQTT 5.0 Adapter。
- [ ]  统一内部 Transport / Publish 类型。
- [ ]  实现 Session Actor。
- [ ]  实现连接状态机和重连策略。
- [ ]  实现 Subscribe / Unsubscribe / Publish。
- [ ]  实现 TLS、客户端证书、WebSocket 和代理。
- [ ]  实现多 Broker 管理。
- [ ]  完成 QoS、Retain、Will 和 MQTT 5 Properties 集成测试。

完成条件：不依赖 UI 可通过自动化测试连接 Broker、收发消息和恢复连接。

### Phase 4 — Message Store 与磁盘归档

- [ ]  实现 MessageMeta 和 PayloadState。
- [ ]  实现 Hot Payload Store。
- [ ]  实现全局内存 Budget Manager。
- [ ]  实现有界 Archive Queue。
- [ ]  实现 SQLite schema 和 migration。
- [ ]  实现单 Writer 批量事务。
- [ ]  实现归档成功后释放 Hot Bytes。
- [ ]  实现冷数据分页读取。
- [ ]  实现磁盘配额和 retention。
- [ ]  实现磁盘异常、重试和状态提示。
- [ ]  实现存储压力测试和崩溃恢复测试。

完成条件：内存溢出后旧消息可以完整落盘并重新读取；内存和磁盘不会无限增长。

### Phase 5 — Decoder 与 App Core

- [ ]  实现 Raw / UTF-8 / JSON / Hex / Base64。
- [ ]  实现按需解码和有界 Decoder Worker。
- [ ]  实现 Commands / Queries / Events。
- [ ]  实现 MessageRepository 和 TopicRepository。
- [ ]  实现 UI Delta Coalescer。
- [ ]  实现消息搜索和历史分页接口。
- [ ]  实现连接配置和凭证引用。

完成条件：核心逻辑通过 Mock UI / Integration Test 独立运行。

### Phase 6 — GPUI 界面

- [ ]  主窗口和布局系统。
- [ ]  Connection Sidebar。
- [ ]  Connection Editor。
- [ ]  Virtual Topic Tree。
- [ ]  Virtual Message Table。
- [ ]  Payload Inspector。
- [ ]  Publish Composer。
- [ ]  Subscription Manager。
- [ ]  Statistics Panel。
- [ ]  Settings 和主题。
- [ ]  键盘、焦点、剪贴板和无障碍验证。

完成条件：高频消息接收时 UI 仍可输入、滚动、切换和查看历史。

### Phase 7 — 稳定性与发布

- [ ]  24 小时持续运行。
- [ ]  内存增长和资源泄漏排查。
- [ ]  SQLite 配额、WAL 和 checkpoint 压测。
- [ ]  三平台打包和升级测试。
- [ ]  许可证与第三方依赖审查。
- [ ]  发布说明、用户文档和故障诊断信息。
- [ ]  最终与原版进行同负载对比。

完成条件：所有 P0 验收用例通过，性能报告可复现，已知限制公开记录。

## 13. Codex 执行规范

### 13.1 工作方式

1. 每次开始任务前先检查本地文档是否存在。首次执行时先完成 Phase -1：当前仓库尚无 `docs/SPEC.md`、`docs/TASKS.md` 和 `docs/ADR/`，应以本 Notion 页面为初始架构基线并按 Phase -1 创建这些文件；如果 Codex 无法读取 Notion，必须由项目维护者先提供本页导出内容。完成引导后，每次任务开始都必须先阅读本地 `docs/SPEC.md`、`docs/TASKS.md` 和全部 ADR；文件缺失时先报告并补齐，不得假装已经阅读。
2. 每次只实施一个 Phase 或一个可独立验收的子任务。
3. 开始编码前先列出涉及的 Crate、接口和测试。
4. 不允许为了快速通过编译而把业务逻辑塞进 UI 层。
5. 不允许引入无界 Channel、无界 Vec 或不受控缓存。
6. 不允许在 GPUI 主线程执行网络、磁盘和大 Payload 解码。
7. 不允许静默截断或丢弃消息。
8. 新增依赖前说明必要性；依赖版本必须进入 Cargo.lock。
9. 对 GPUI Kit API 以当前固定版本文档和示例为准，不照搬旧版 GPUI API。
10. 每个任务完成后运行 fmt、clippy、相关单测和集成测试，并报告未通过项。
11. 重要设计变化先更新 ADR，不得悄悄改变架构。
12. 不得把性能目标描述成已经实现；必须提供基准结果。

### 13.2 推荐开发者工具命令

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test -p topic-engine
cargo test -p message-store
cargo test -p archive-sqlite
cargo run -p desktop
```

GPUI Kit 提供面向 AI 编码工具的 Skills 和可运行示例。项目初始化时可研究并安装官方 Skill：

```bash
npx skills add longbridge/gpui-kit
```

Codex 应先读取该 Skill 中的框架初始化、组件、布局、事件、异步和测试指南，再实现 UI。

### 13.3 每个任务的交付格式

- 实现内容。
- 修改的 Crate / 文件。
- 对外接口变化。
- 新增测试。
- 执行的命令和结果。
- 性能数据（如果涉及性能）。
- 未解决问题和下一步。
- 是否修改 SPEC 或 ADR。

## 14. 风险与 ADR 清单

| ADR | 主题 | 初始结论 | 状态 |
| --- | --- | --- | --- |
| ADR-0001 | UI 框架 | GPUI + GPUI Kit | 待三平台验证 |
| ADR-0002 | MQTT Client | rumqttc-next + rumqttc-v4-next Adapter | 待协议验证 |
| ADR-0003 | 消息存储 | Hot Memory + SQLite WAL Cold Archive | 推荐采用 |
| ADR-0004 | Topic 索引 | Trie + Segment Interner | 推荐采用 |
| ADR-0005 | UI 刷新 | Delta + Coalescing + Virtualization | 推荐采用 |
| ADR-0006 | 凭证 | OS Keychain | 推荐采用 |
| ADR-0007 | 发布 | cargo-dist / cargo-packager | 待打包验证 |

### 主要风险

- GPUI / GPUI Kit 版本演进：固定依赖版本和 Cargo.lock；升级必须经过三平台 CI。
- MQTT 客户端协议差异：适配层隔离；QoS、ACK、重连、代理必须做集成测试。
- SQLite 归档吞吐：先批量写入基准；如果不达标，再考虑 Segment Store。
- 磁盘写入失败：队列有界、背压、可观测状态和明确数据保留策略。
- 大量 Topic 的 UI 性能：强制虚拟化；不允许创建全量 UI 节点。
- 凭证和消息隐私：OS Keychain、日志脱敏、明文历史库告知用户。
- 原项目许可证：未解决之前，不直接复用原代码、图片、图标或文案。

## 15. 原项目问题与重构依据

原项目：[thomasnordquist/MQTT-Explorer](https://github.com/thomasnordquist/MQTT-Explorer)

本次重构的关注点包括：

- 原项目采用 Electron + TypeScript，重构目标是消除 Chromium 运行时和跨进程消息传递成本。
- Topic 树必须从渐进式全量渲染转为真正虚拟化。
- 原项目历史上出现过大 Topic 数量导致 DOM 节点和内存压力的问题：[Issue #103](https://github.com/thomasnordquist/MQTT-Explorer/issues/103)。
- 用户反馈过消息更新时 GUI 列表跳动、难以稳定选择 Topic：[Issue #612](https://github.com/thomasnordquist/MQTT-Explorer/issues/612)。
- 用户反馈过 Payload 长度限制和截断问题：[Issue #836](https://github.com/thomasnordquist/MQTT-Explorer/issues/836)。

### 许可证阻塞项

原仓库 package.json 的 license 字段与 [LICENSE.md](http://LICENSE.md) 文本所标识的许可证存在不一致。必须由维护者或法律顾问确认实际适用授权。确认前：

- 不直接复制原项目源代码到新仓库。
- 不复制原项目图标、图片和品牌资源。
- 可以独立实现 MQTT 协议功能和通用产品能力，但应避免复制受保护的表达性内容。
- 新项目自己的许可证应在确认代码来源和第三方依赖后单独决定。

## 16. 官方资料与依赖入口

- 原项目：[MQTT Explorer GitHub](https://github.com/thomasnordquist/MQTT-Explorer)
- 原项目架构和问题：[Issue #103](https://github.com/thomasnordquist/MQTT-Explorer/issues/103)、[Issue #612](https://github.com/thomasnordquist/MQTT-Explorer/issues/612)、[Issue #836](https://github.com/thomasnordquist/MQTT-Explorer/issues/836)
- GPUI Kit：[GitHub](https://github.com/longbridge/gpui-kit)、[官方文档](https://gpui-kit.com/)
- GPUI Kit AI Skills：[Skills 安装说明](https://github.com/longbridge/gpui-kit#skills-for-ai-coding-agents)
- MQTT 5 Rust Client：[rumqttc-next docs](https://docs.rs/rumqttc-next/latest/rumqttc/)
- MQTT 3.1.1 Rust Client：[rumqttc-v4-next docs](https://docs.rs/rumqttc-v4-next/latest/rumqttc/)
- Tokio：[官方文档](https://docs.rs/tokio/latest/tokio/)
- Bytes：[官方文档](https://docs.rs/bytes/latest/bytes/)
- rusqlite：[官方文档](https://docs.rs/rusqlite/latest/rusqlite/)
- SQLite WAL：[官方文档](https://www.sqlite.org/wal.html)
- Keyring：[Rust crate](https://docs.rs/keyring/latest/keyring/)
- cargo-dist：[项目文档](https://axodotdev.github.io/cargo-dist/)

---

## 最终验收定义

只有同时满足以下条件，才认为 MQTT Explorer Next 第一版完成：

- Windows、macOS、Linux 均能安装、启动、连接 Broker 和正常退出。
- MQTT 3.1.1 与 MQTT 5.0 核心功能通过协议测试。
- 大量 Topic 使用虚拟列表，不会把全部节点创建成 UI 组件。
- 高频消息接收不阻塞 UI。
- 内存达到预算后，旧消息可完整归档到磁盘并重新读取。
- 磁盘达到配额后按策略淘汰，数据状态明确。
- 磁盘写入失败、队列积压和消息丢弃均有可见状态。
- 大 Payload 不会被静默截断。
- 长时间运行的内存和磁盘占用保持在可配置预算范围内。
- 与原版在同一环境下完成性能对比，并保存可复现报告。

**实施优先级：先验证 GPUI / MQTT Client / SQLite，再做 Rust Core，最后建设完整 UI。不要先做漂亮界面，再发现底层存储和协议适配无法满足目标。**