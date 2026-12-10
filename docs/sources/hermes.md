---
source: hermes-pilot
verification: verified-local
updated: 2026-12-11
---

# Hermes Agent 用量采集规格

Hermes 通过 `google-ai-ultra` OAuth 使用 Google 的 Third-Party Coding Agents Pilot，目前仅管理员可用，额度独立于 Antigravity 家庭共享池。采集默认关闭，通过 `agy-agent init --hermes-pilot`（同时传入 `--server` 和 `--token`）显式启用。启用后用量以 `source = "hermes-pilot"` 上报，仅在「我的明细」中单独展示。`--hermes-provider` 可覆盖账本的 provider 过滤条件，采集源仍为 `hermes-pilot`。Hermes 实际消耗 `agy` 家庭共享额度的采集机制待接入，当前跳过。

旧版采集器用 `hermes` 标记 OAuth 桶。这些桶保留在服务端数据库中，仪表盘会忽略该旧标签。启用试点后，采集器会沿用本地 Hermes 游标并以 `hermes-pilot` 上报累计桶。

Hermes 的 `state.db` 保存按会话和计费路由累计的 token 与模型调用次数。`session_model_usage` 能按 `google-ai-ultra` 精确筛选**账本已归因的路由用量**。它只保存每个累计行的首末记账时间，跨桶的 5 分钟或 15 分钟历史用量只能近似归档。启动周期采集后，可以按两次快照之间的增量缩小归档误差。

## 数据源与发现

- 发现平台默认 Hermes 根目录、环境变量 `$HERMES_HOME` 指向的目录，以及默认根目录下的 `profiles/<name>/`。macOS 和 Linux 默认 `~/.hermes`，Windows 当前实现优先 `%LOCALAPPDATA%/hermes`。每个 home 的账本是 `state.db`，同一物理库只采集一次。按这些位置显式发现，避免递归导入备份或导出的数据库。多 profile 必须各自读取和维护游标，再按设备合并用量。[官方会话存储文档](https://hermesagent.com/docs/developer-guide/session-storage) · [官方 profile 文档](https://hermesagent.com/docs/user-guide/profiles)
- 本机验证使用默认 home 的非空 WAL 快照，账本 `schema_version=35`，安装源码提交 `2e0157dd93`。本机没有命名 profile，隔离路径由已安装实现 `hermes_constants.py` 和官方文档确认。可读模式应以副本的 `sqlite_master`、`PRAGMA table_info` 和主键为准。

| 位置 | 字段与粒度 |
| --- | --- |
| `session_model_usage` | 首选。主键为 `(session_id, model, billing_provider, billing_base_url, billing_mode, task)`，这些列均为 `TEXT`。计数及成本是累计值。`first_seen`、`last_seen` 为 `REAL`，单位是 Unix 秒，可有小数。普通写入用记账事务中的 `time.time()` 初始化两列，后续只覆盖 `last_seen`。一个行可覆盖许多用户轮次和模型调用。 |
| `sessions` | 一会话一行。`model`、`billing_provider` 为 `TEXT`，记录会话上的单个路由，可随换模型更新。其累计计数可能混合多个路由。`started_at`、`ended_at`、`last_activity_at` 为 Unix 秒，后两者可为空。旧库诊断可读取这些元数据，单凭会话路由无法证明整段历史都属于 Ultra。 |
| `messages` | `timestamp REAL` 为消息的 Unix 秒。`token_count INTEGER` 是可空的消息字段，表内缺少四类用量与逐次计费路由。一次用户输入可引起多次模型调用，工具消息和压缩后的消息也可能产生多行。 |

主循环传入一次 `response.usage` 的计量增量，账本将它累加到同一主键。`task=''` 是主循环，非空 `task` 可记录辅助或轮次专用路由。辅助写入可只更新路由表，`sessions` 的绝对累计更新仅更新会话摘要。v20 迁移可以从旧 `sessions` 补种路由行，其 `first_seen` 取 `started_at`，`last_seen` 取 `ended_at` 或 `started_at`。这类行可能继承旧数据的混合路由，且即使字段齐全也只代表估算归因。v22 将 `task` 加入主键。实现依据为安装源码 `persistence/sqlite/conversation/_store/usage.py`、`persistence/sqlite/_schema.py` 和 `agent/turn_usage.py`。

默认按 `session_model_usage.billing_provider = 'google-ai-ultra'` 精确过滤，并保留该行的原始 `model`，例如 `gemini-4-neon`、`gemini-4-hydrogen`。计入账本上显式归属同一 provider 的主循环和辅助用量，并各取一次。缺失 provider、未知模型和未验证的渠道别名应跳过并记录本地覆盖统计。旧库仅有 `sessions`，或发现会话计数多于可归因的路由计数时，保留本地诊断；需要历史回填时，单独标记迁移行的来源与精度。`sessions` 与路由表不能相加。

首份快照有 9 个 `google-ai-ultra` 会话摘要、13 个同 provider 的路由行，其中主循环 9 行、其余任务 4 行。9 个主循环行的 `api_call_count` 均大于 1，且首末时间均跨过 5 分钟与 15 分钟边界。全库 264 个有调用计数的会话均有主循环路由行，且调用次数和与会话计数相同。随后复核的快照中，14 个 Ultra 路由行均有缓存命中和 thinking 计数，thinking 均小于或等于 output，估价均非零。部署后仍需检查旧 schema、迁移数据和计量缺口。

## 映射到 `usage_buckets`

| 目标字段 | 取值 |
| --- | --- |
| `member_id`、`device_id` | 使用 agy-fam 的上报认证和设备登记。 |
| `source`、`model` | 固定 `hermes-pilot`，模型取命中的账本行。 |
| `bucket_start` | UTC Unix 秒，`floor(t / width_s) * width_s`。每套部署固定选 `width_s=300` 或 `900`，因为服务端唯一键没有桶宽。桶为左闭右开。 |
| `input_tokens` | `input_tokens INTEGER`，Hermes 已规范化为未缓存输入。 |
| `cached_tokens` | `cache_read_tokens INTEGER`，缓存命中读取量。`cache_write_tokens` 是独立指标，现有目标字段无对应项，本机样本均为零。 |
| `output_tokens` | `output_tokens INTEGER`。已安装 Gemini 原生适配器将可见输出 `candidatesTokenCount` 与 `thoughtsTokenCount` 相加后写入该口径。 |
| `thinking_tokens` | `reasoning_tokens INTEGER`，对应 Gemini 的 `thoughtsTokenCount`。在该路由上它是 `output_tokens` 的子集，汇总生成量时直接取 `output_tokens`。参见 `$HERMES_HOME/plugins/google/native_adapter.py` 与安装源码 `agent/usage_pricing.py`。 |
| `request_count` | `api_call_count INTEGER`。主循环在收到带 usage 的模型响应后上报 1，辅助任务可一次上报多个。一个用户轮次可以产生多个计数。失败重试、缺少 usage 的响应和适配器内部多跳与账本计数之间没有一一对应关系。 |
| `est_cost_usd` | `estimated_cost_usd REAL`，保持 Hermes 账本估价。订阅包含用量的估价可以为零。共享池额度以 `quota_snapshots` 为准。 |
| `updated_at` | 交由服务端按写入时间更新。 |

5 分钟和 15 分钟两种分辨率共用以下入桶规则。首次回填或首次观察到一条已有累计值的行，整行按 `last_seen` 归桶。首末时间同桶时，可把普通路由行的全部**记账量**归入该桶。若跨桶，保留本地近似标记。后续观察到同一行增加时，把相对上次快照的增量归入当前 `last_seen` 的桶。若两次快照间隔跨桶，该增量同样可能被集中到末桶。采样应短于桶宽。停机恢复、延迟写入与批量提交仍会产生跨桶误差。

## 增量扫描与幂等上报

1. 对每个库以主库与 WAL 文件的身份、大小、mtime 和 ctime 判断是否需要重扫。发现变化时，在私有临时目录复制 `state.db` 和存在的 `state.db-wal`。核对复制前后主库与 WAL 的身份、大小及时间一致，确认未出现回滚日志，再以 `mode=ro` 和 `query_only=ON` 打开副本。WAL 快照不能使用会跳过 WAL 的打开方式。副本连接关闭后立即清理目录，遇到重写或轮转则重试。未获得一致快照时保留上次状态。
2. 使用显式列扫描目标 provider 的累计行。首版可在每次文件变化后扫描该 provider 的全部行并比较本地状态，这能捕获长会话、补写和时间戳回拨。优化时可为 `last_seen` 使用带重叠的时间窗口，辅以定期全量对账。`started_at`、消息 ID 和单独的全局 `MAX(last_seen)` 都不足以作为排他的高水位。
3. 本地游标按库身份和完整路由主键保存计数向量、首末时间及已分配增量。本地完整主键可用带本机密钥的摘要表示。旧行只因 Hermes 剪枝消失时保留已计入的历史与去重状态。对计数下降、主键重写或数据库替换先触发对账，暂停受影响行，避免把回滚或恢复的旧累计当成新增。文件身份变化可以触发重扫，不能单凭 inode 变化重置去重状态。
4. 本地原子提交路由快照游标、已累加的桶以及待发送记录。合并设备上各 profile 和任务对同一桶的贡献，向服务端按 `(device_id, source, model, bucket_start)` 上报**桶的完整累计值**。服务端用覆盖式 `UPSERT`，同桶上报按生成顺序发送或使用版本校验，避免旧重试覆盖新值。成功应答后再清除相应待发送记录。只发送协议中的时间桶、模型和聚合用量。

## JSONL 与诊断日志

- 默认 home 的 `sessions/` 未发现 `.jsonl`。结构扫描只读取字段形状并抹去字符串值。`cron/usage_audit.jsonl` 按一次任务执行写一行，`ts` 是毫秒精度的 RFC3339 UTC 字符串。脱敏结构示例为 `{"ts":"2000-01-01T00:00:00.000Z","model":"example-model","prompt_tokens":120,"completion_tokens":21,"total_tokens":141}`。其写入字段缺少 provider、缓存命中、thinking 和 API call count。其他本机 JSONL 样本也未发现覆盖这些字段的通用逐次账本。`sessions/` 中的请求转储是诊断数据。本机样本仅确认其顶层含 `timestamp`、`request`、`error` 等结构。依据为安装源码 `cron/scheduler.py` 与 `agent/agent_runtime_helpers.py`。
- `$HERMES_HOME/logs/agent.log` 及轮转文件中观察到 191 条 `google-ai-ultra` 的 `API call #…` 行。每行有无时区的日志时间、`model`、`provider` 和 `in/out/total`，93 条带缓存读取字段。此处 `in` 是含缓存的 prompt 总量，`out` 沿用响应的 output 口径。日志行缺少独立 thinking 数、统一的稳定去重键和完整辅助调用覆盖。轮转与日志级别会影响保留范围。可用于检查调用时间及排查差异，分桶统一以 SQLite 累计量为输入。依据为安装源码 `agent/turn_usage.py` 和 `hermes_logging.py`。
