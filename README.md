# agy-fam

面向 **Google AI Ultra 家庭共享** 场景的 Antigravity（`agy`）额度与成员用量看板。

解决官方家庭共享无法查看各成员用量的问题：在统一的 Web 页面中实时查看共享池的 **5h / 周限额水位**，以及按成员维度归因的 **多端 / 多 Agent 用量对比（区分自己与别人）**。

---

## 一、核心目标

- **共享池限额可视**：展示各模型池（如 Gemini、Claude & GPT）的 5 小时与 7 天（周）剩余额度及重置倒计时。
- **成员用量归因**：全员可访问 Web 看板，以当前登录者为「我」视角，区分**自己**与**别人**的消耗（支持下钻设备、采集源、模型维度）。
- **多 Agent 可插拔采集**：默认采集原生 `agy`、Magpie 和 T3 Code 的用量，可选采集独立的 `hermes-pilot` 用量。采集端覆盖 macOS / Windows / Linux，零运行时依赖，只读本地记录且不上传对话内容。
- **单容器轻量部署**：服务端与前端一体打包进单个 Docker 容器，直接部署在 Unraid 并通过 Cloudflare Tunnel 暴露。

---

## 二、整体架构（Hub-and-Spoke）

采用**中心服务端 Docker 化 + 采集端解耦**架构，将常驻 Web/存储与有状态采集彻底分离：

```text
                    公网 HTTPS (Cloudflare Tunnel)
                                  │
                                  ▼
           ┌─────────────────────────────────────────────┐
           │     Unraid Docker（单容器：Web + API + DB）   │
           │                                             │
           │  • Web Dashboard（全员可看，按身份动态视角）   │
           │  • 成员接入引导页（生成三端一键安装命令）       │
           │  • Ingest API（用量上报 / 额度上报 / 心跳）    │
           │  • SQLite 单文件存储（映射宿主机持久化目录）    │
           └──────────────────────▲──────────────────────┘
                                  │ HTTPS + 个人专属 Token
        ┌─────────────────────────┼─────────────────────────┐
        │                         │                         │
  [Ubuntu VM]               [macOS / Windows / Linux]   [成员浏览器]
  跨平台采集端                跨平台采集端                  手机 / 电脑
  • Quota Probe: 开         • Usage Collector: 开        • 登录自己视角
  • Usage Collector: 可选   • Quota Probe: 可选           • 看限额 & 自己 vs 别人
  • 24h 定时推送 5h/周限     • 只读采集 CLI + GUI 用量      • 复制命令接入新设备
```

### 关键设计原则

1. **双流解耦**：共享池额度快照（`quota_snapshots`）与成员用量分桶（`usage_buckets`）独立上报、独立存储。平时由常在线的 Ubuntu VM 定时推送限额水位，其他活跃客户端也可按需附带额度作为高可用补充。
2. **幂等上报**：采集端按固定时间桶（5min / 15min）归一化并增量上报，服务端按联合主键 `Upsert`，断网重传或休眠唤醒均不会重复记账。
3. **隐私边界**：采集端仅上传聚合指标（时间桶、模型、CLI/GUI、Token/调用统计），绝不上传对话内容、代码路径或项目名。
4. **风控边界**：本地用量坚持 100% 只读本地存储、零模型 Token 消耗；额度探针采用可插拔接口与低频轮询（10–15 分钟），规避高频访问未公开接口的风险。
5. **极简家庭身份体系**：管理员预建成员并分发独立凭证（Web 访问凭证与设备上报 Token 隔离）；看板支持全局切换「实名透明模式」或「仅区分自己 / 其他成员模式」。

---

## 三、技术栈选型

| 层级 | 选型 | 说明 |
| :--- | :--- | :--- |
| **后端 & 采集端** | **Rust**（Cargo Workspace） | 共享协议类型、零运行时依赖单文件分发、极低内存占用 |
| **Web 框架 & 静态托管** | `axum` + `tokio` + `rust-embed` | 前端静态产物直接内嵌进服务端二进制，单容器运行 |
| **数据库** | `rusqlite`（`bundled` + WAL 模式） | 内置 SQLite 静态编译，无外部依赖，备份即复制单文件 |
| **采集端 CLI / HTTP** | `clap` + `reqwest`（`rustls`） | 无系统 OpenSSL 依赖，跨平台行为一致 |
| **Web 前端** | React + TypeScript + Vite + Tailwind | 轻量响应式看板，适配电脑与手机浏览器 |
| **三端构建与发布** | GitHub Actions 原生矩阵构建 | `macos-latest` / `windows-latest` / `ubuntu-latest` 各自原生编译，避免交叉编译 C 依赖问题 |

---

## 四、核心数据模型（SQLite）

1. **`members`（成员表）**
   - `id`, `name`, `role` (`admin` / `member`), `web_token_hash`, `ingest_token_hash`, `enabled`, `created_at`
2. **`devices`（设备与探针心跳表）**
   - `id`, `member_id`, `device_name`, `os` (`macos` / `windows` / `linux`), `agent_version`, `is_quota_probe`, `last_seen_at`
3. **`quota_snapshots`（共享池限额时序表）**
   - `id`, `captured_at`, `source_device_id`, `pool_name`, `remaining_5h_pct`, `reset_5h_at`, `remaining_7d_pct`, `reset_7d_at`
4. **`usage_buckets`（成员用量分桶表）**
   - `member_id`, `device_id`, `source`（采集源，如 `agy-cli` / `agy-gui` / `hermes-pilot`，可扩展）, `model`, `bucket_start`, `input_tokens`, `cached_tokens`, `output_tokens`, `thinking_tokens`, `request_count`, `est_cost_usd`, `updated_at`
   - 唯一约束：`(device_id, source, model, bucket_start)`
5. **`settings`（全局配置表）**
   - KV 配置：`visibility_mode`（`transparent` / `anonymous_others`）、`probe_stale_minutes`（探针超时告警阈值）等。

---

## 五、API 契约分区

| 分区 | 鉴权方式 | 主要端点 |
| :--- | :--- | :--- |
| **上报面** | `Bearer <ingest_token>` | `POST /api/v1/ingest/usage`（用量分桶 + 心跳）<br>`POST /api/v1/ingest/quota`（5h / 周限快照） |
| **看板面** | `HttpOnly Cookie`（个人访问码/链接登录） | `GET /api/v1/dashboard/summary?range=5h\|7d\|30d`<br>`GET /api/v1/dashboard/me?range=...`<br>`GET /api/v1/dashboard/install-guide` |
| **管理面** | `admin` 角色 Cookie | `GET/POST/PATCH /api/v1/admin/members`<br>`GET /api/v1/admin/devices`<br>`PATCH /api/v1/admin/settings` |
| **分发面** | 公开 / 轻量校验 | `GET /dl/agy-agent-{os}-{arch}`<br>`GET /install.sh`、`GET /install.ps1` |

---

### 我的明细与家庭趋势

`GET /api/v1/dashboard/me?range=5h|7d|30d` 使用当前登录会话，默认范围为 `5h`。原有本人汇总、来源、模型、设备、试点及 `time_series` 字段保留。新增的 `trend` 与本人汇总在同一读取事务内生成。

| `trend` 字段 | 含义 |
| --- | --- |
| `viewer_id`、`visibility_mode` | 本人标识和当前可见性。管理员也遵循同一可见性 |
| `start`、`end`、`base_seconds` | 服务端 Unix 秒边界和基础桶宽。5h、7d、30d 分别为 300、3600、21600 秒 |
| `sample_seconds`、`stale_seconds` | 探针配置的采样周期和过期阈值 |
| `usage[]` | 每条含 `pool`、桶起点 `at`、`is_self`、`member_id`、`member_name`、`model` 和 `amount`。本人按模型返回，其他人的模型为空 |
| `history[]` | 每池按 `at` 升序的额度观测，含 `pool_name`、两个窗口的剩余百分比和重置时间。保留范围前最后一条，同秒取最后写入值 |
| `unassigned` | 全体成员无法归池的用量汇总，结构同 `amount` |

`transparent` 会展示其他成员的显示名、标识和分时用量。`anonymous_others` 将他人按池和基础桶合并，身份字段为空。两种模式的趋势都不返回他人的设备、来源和联系方式。家庭趋势排除 `hermes` 和 `hermes-pilot`。

`amount` 包含 `tokens`、`requests`、`usd` 和 `partial`。每条用量优先使用已存估价，缺失时按模型估价。有用量但无价格时 `usd` 为 null，部分计价时 `partial` 为 true。旧汇总字段也可包含 `partial: true`。页面用 $0.00 表示无用量的空桶。

用量桶锚定查询起点，左闭右开，查询终点并入末桶。全范围跟随最新数据，缩放后刷新保留绝对视窗和所选时间，视窗超出查询边界时保持宽度平移至范围内，光标越界时移至最近的视窗边缘。柱的边界会随服务端查询起点重新对齐。额度来自独立观测，期间消耗按相邻有效观测的重叠时长分摊，跳过重置和超过采样周期 2.5 倍的间隔。详见[趋势规格](docs/specs/dashboard-charts.md)。

## 六、采集端（`agy-agent`）设计

- **子命令**：
  - `agy-agent init --server <url> --token <token> [--probe] [--hermes-pilot]`：写入配置并测试连通，可用 `--schedule` 注册后台定时任务。
  - `agy-agent sync`：执行一次全量已启用采集源扫描（及探针采集）并上报。
  - `agy-agent status`：查看采集源、Hermes 家庭池占位状态、试点开关与最近同步状态。
  - `agy-agent uninstall`：卸载系统定时任务并清理本地配置。
- **可插拔采集源架构（`SourceParser` Trait）**：
  - 每个 Agent 封装为独立解析模块，统一实现「本机路径发现 → 只读增量解析 → Provider 过滤 → 归一化为 `UsageBucket`」；
  - 内置采集源
    - `hermes-pilot`：仅显式启用时采集 Hermes 的 `google-ai-ultra` OAuth 独立试点用量。Hermes 的家庭共享池采集待接入。详见 [Hermes 采集规格](docs/sources/hermes.md)。
    - `agy`（拆分为 `agy-cli` / `agy-gui`）：默认只读解析 Antigravity 本地日志与 SQLite。
    - `magpie` 默认启用，采集 Magpie 的 `agy-cli` / `agy-tui` 流量，按 `google_email` 过滤成员用量。详见 [Magpie 采集规格](docs/sources/magpie.md)。
    - `t3code` 默认启用，采集 T3 Code 中使用个人 Google OAuth 的 Antigravity 用量。详见 [T3 Code 采集规格](docs/sources/t3code.md)。
  - 后续新增其他工具（如其他 CLI / 代理网关）只需新增一个 `SourceParser` 实现，服务端与数据库无需改动。
- **三端后台调度**：macOS `launchd` / Linux `systemd --user` timer / Windows 计划任务。
- **本地只读容错**：按 OS 适配落盘路径；Windows 下对 SQLite/WAL 采用只读临时快照避免文件锁冲突；每次回溯扫描最近活跃窗口确保进行中的会话实时更新。

---

## 七、规划目录结构

```text
agy-fam/
├── Cargo.toml               # Rust Workspace 定义
├── crates/
│   ├── protocol/            # Server 与 Agent 共享数据结构 (serde)
│   ├── server/              # Unraid Docker 服务端 (axum + rusqlite + rust-embed)
│   └── agent/               # 跨平台采集端 (clap + CLI/GUI 只读采集 + 探针 + 调度器)
├── web/                     # React + TypeScript + Vite + Tailwind 前端看板
├── .github/workflows/       # 三端 agent 原生矩阵构建 + Docker 镜像发布
├── Dockerfile               # 多阶段构建（前端 + 服务端单容器）
└── docker-compose.yml       # Unraid 部署清单（挂载 SQLite 数据卷）
```

---

## 八、分阶段路线图

- **Phase 0（数据探查）**：
  - 本机只读探查 `hermes` 本地会话/用量存储格式与 Provider 字段；
  - 结合开源参考项目（`yuhuan-dev/antigravity-usage-monitor`、`Xieduuu/antigravity-quota-monitor`）源码及本机已有历史记录，确认 `agy`（CLI / GUI）本地存储格式与额度获取方式（无需等待周额度恢复）。
- **Phase 1（核心闭环）**：搭建 Rust Workspace + Unraid 单容器 Server + SQLite + 基础看板（5h/周限 + 成员对比）+ macOS/Linux 采集端（优先跑通 `hermes` + `agy` 解析，Ubuntu 跑探针，MacBook 跑用量）。
- **Phase 2（家庭全员化）**：补齐 Windows 采集端适配、Web 内置三端一键接入引导与二进制自托管分发、完善探针离线告警与可见度策略切换。
- **Phase 3（体验增强）**：历史趋势图、消耗速率与耗尽预测（Runway）、低余量 / 探针异常通知（Webhook / Telegram 等）。
