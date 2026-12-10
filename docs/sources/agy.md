---
source: agy
verification: partial-local-verified
references:
  - https://github.com/yuhuan-dev/antigravity-usage-monitor
  - https://github.com/Xieduuu/antigravity-quota-monitor
  - https://antigravity.google/docs/cli/commands/usage/
updated: 2026-12-10
---

# Antigravity 用量与额度采集规格

`agy-cli` 和 `agy-gui` 从本机记录生成设备与成员用量。Ubuntu VM 单独通过官方 `agy usage --json` 读取额度快照。近 5 小时及近 7 天的日志汇总用于解释成员用量，共享额度百分比和重置时间取自额度提供方。开源参照版本为 usage-monitor v1.6.2（`d86dca4`）与 quota-monitor v0.4.0，历史 RPC 实现对照 v0.3.1。[1][2][17]

## 三端落盘路径

| 入口 | macOS | Windows | Linux |
| --- | --- | --- | --- |
| `agy-cli` 会话根 | `~/.gemini/antigravity-cli` | `%USERPROFILE%\.gemini\antigravity-cli` | `~/.gemini/antigravity-cli` |
| `agy-gui` Desktop 2.0 会话根 | `~/.gemini/antigravity` | `%USERPROFILE%\.gemini\antigravity` | `~/.gemini/antigravity` |
| `agy-gui` IDE 会话根 | `~/.gemini/antigravity-ide` | `%USERPROFILE%\.gemini\antigravity-ide` | `~/.gemini/antigravity-ide` |
| Desktop 应用数据目录 | `~/Library/Application Support/Antigravity` | `%APPDATA%\Antigravity` | `${XDG_CONFIG_HOME:-~/.config}/Antigravity` |
| IDE 应用数据候选目录 | `~/Library/Application Support/Antigravity IDE` | `%APPDATA%\Antigravity IDE` | `${XDG_CONFIG_HOME:-~/.config}/Antigravity IDE` |
| Desktop 宿主日志候选目录 | `~/Library/Logs/Antigravity`，其次为应用数据目录下的 `logs` | 应用数据目录下的 `logs` | 应用数据目录下的 `logs` |

会话根来自 usage-monitor 的产品根发现逻辑。它同时搜索 `antigravity-idea` 兼容根，支持 `ANTIGRAVITY_GEMINI_DIR` 和显式产品目录。`%APPDATA%` 的默认值为 `%USERPROFILE%\AppData\Roaming`。应用数据路径用于识别宿主，采集入口在会话根。Windows 和 Linux 路径为源码支持的默认值或候选值。quota-monitor 默认只发现 Desktop 和 IDE 的 `brain`，另支持 `ANTIGRAVITY_BRAIN_DIR` 覆盖。[3][4][14]

| 会话根内相对路径 | 采集用途 |
| --- | --- |
| `brain/<会话 ID>/.system_generated/logs/transcript.jsonl` | 逐步用量。缺失时尝试同目录的 `transcript_full.jsonl`，限制回读大小。 |
| `conversations/<会话 ID>.db` 与同名 `-wal` | 新版会话轨迹、生成元数据及每步用量。 |
| `conversation_summaries.db` 与同名 `-wal` | 会话索引和父子关系。按 `conversation_id` 关联，可用 `conversation_parents.parent_id` 补全关系。 |
| `annotations/<会话 ID>.pbtxt` | 开源代码读取顶层 `title` 供 UI 展示。采集器只需识别文件存在，标题无需读取。 |
| `conversations/<会话 ID>.pb` | 旧版二进制会话轨迹。对这类会话先用配套 transcript。只有 `.pb` 时记录覆盖缺口，直到取得可核对的离线解码样本。 |

usage-monitor 自己生成的 `trajectory_store.sqlite` 和 `trajectory_usage_cache.json` 属于插件账本或缓存。[3] 直接读取 Antigravity 会话根即可部署独立采集器。[6][13][14]

## `usage_buckets` 字段映射

JSONL 每行是一条步骤记录。首期识别 `PLANNER_RESPONSE` 及其有明确映射的 `CORTEX_STEP_TYPE_PLANNER_RESPONSE`，使用当前步骤自身的用量。[5][14] SQLite 从 `steps(idx, step_type, status, metadata)` 读取步骤，`metadata` 是 Protobuf BLOB。按 `idx` 关联 `gen_metadata(idx,data)`，同一步的生成元数据可补足模型标识。[6][19][20] `trajectory_meta` 提供轨迹与会话键，父轨迹引用需保留原始步骤归属。摘要库与 `.pbtxt` 提供索引或注释。[6][7]

| 目标 | transcript 字段 | SQLite 解码字段与规则 |
| --- | --- | --- |
| `model` | `model`，缺失时取同一步的 `generator_model` 或 `response_model` | 同一步的 `metadata.modelUsage.model`、响应模型或 `gen_metadata` 的 `chatModel.model`。模型字段冲突时保留主字段并记录诊断。`ModelUsage` 的 wire tag 为 `1`，支持枚举和字符串。 |
| `bucket_start` | `created_at`，兼容 `createdAt` | `metadata.createdAt`。统一解析为 UTC，向下对齐部署配置的 5 或 15 分钟桶。无有效时间的步骤不入桶。 |
| `input_tokens` | `input_tokens` | `modelUsage.inputTokens`（tag `2`）。本地轨迹采用未命中缓存的输入口径。 |
| `cached_tokens` | `cache_read_tokens` | `modelUsage.cacheReadTokens`（tag `5`）。单列记录缓存读取量。 |
| `output_tokens` | `output_tokens` | `modelUsage.outputTokens`（tag `3`）。保留原始总输出口径。 |
| `thinking_tokens` | 可选 `thinking_tokens` | `modelUsage.thinkingOutputTokens`（tag `9`），或同一步可核实的 planner / generator 元数据。旧格式缺字段时记录覆盖缺口。如现有列必须为整数，落 `0` 并在采集状态标记缺字段。 |
| `request_count` | 每个通过校验并去重的模型步骤为 `1` | 同一原始步骤只计一次。用户回合、普通工具步骤、进行中或无用量记录的步骤不入账。已记录有效用量的终止步骤按一个已观测调用处理；`CHECKPOINT` 单列待验证。 |

用量计算按 `input_tokens + cached_tokens + output_tokens` 汇总，`thinking_tokens` 是已知输出细分。`response_tokens` / `responseOutputTokens` 可辅助校验。[5][9][20] 字段缺失或版本语义不明时保留可用的原始统计并报告覆盖率，避免从正文估算。官方 headless 模式最终 JSON 的 `usage` 属于整次执行汇总，字段同名但样例口径有别，采集器仅使用逐步本地记录。[18]

从已验证的根派生 `source`（CLI → `agy-cli`，Desktop / IDE → `agy-gui`）。[3] 模型缺失时使用 `unknown`，保留后续同一步补全模型的能力。`device_id` 来自注册设备，`member_id` 由服务端按身份绑定。`updated_at` 记录该版本桶的生成时间，`est_cost_usd` 在缺少可靠价格时留空或按协议标为未知。现有字段未证明一次本地用量实际扣入哪个家庭池，等效价格也无法作为扣费证据。[5][9][20]

### 增量、去重与 Windows WAL

1. **发现与切换。** 初次发现会话后持续回看最近活跃窗口，结合目录枚举、摘要更新时间及文件签名。每会话优先使用有可读步骤的 SQLite，降级时优先 compact JSONL，再考虑 full。[5][6][14] 库被锁、初始化为空壳或临时缺失时保留上次成功结果。SQLite 恢复后以步骤键合并或替换，补足缓存中的字段。体积过大的 full 日志分批处理并报告覆盖范围。[8][13]
2. **JSONL 游标。** 按文件标识、大小和修改时间维护字节偏移，只提交完整换行记录，保留未完成的末行。截断、轮换或同大小重写时重扫该会话并对账。开源 quota-monitor 使用 `mtime_ns + size` 缓存整份解析结果，字节游标是本项目的增量设计。[14]
3. **SQLite 游标。** 同时观察 DB 和 WAL 的文件标识、大小及修改时间，按 `steps.idx` 增量读取，并重读最近尾部以捕获原地状态、模型和用量更新。遇到回退、日志重置或轨迹替换，重做受影响会话。保留原始 `(会话 ID, step_index/idx)` 作为设备侧键，父步骤副本按原始归属合并。同一会话从多个 GUI 根出现时优先去重。缺少稳定步骤键时以会话为单位替换解析结果，再做跨格式对账。[6][8][13]
4. **Windows 锁与只读快照。** 在权限受限的私有临时目录成对复制主库和当前存在的 `-wal`，源 `-shm` 由宿主管理，副本可重建自己的 SHM。复制前后比较文件身份、大小、mtime 和可用的变更元数据，同时检查 WAL 是否出现或消失。出现回滚日志、共享锁拒绝或复制期间变动时，丢弃本轮副本，短退避后重试或延到下一轮。只以 `mode=ro` 打开稳定副本，尽快关闭并删除整个临时目录。不得对宿主库 checkpoint、强行解锁或在有 WAL 时用 `immutable=1` 读主库兜底；主库单独复制可能漏计尚未 checkpoint 的已提交行。[6][8][14]
5. **分桶上报。** 以已确认的本地步骤账本重算受影响桶，按 `(device_id, source, model, bucket_start)` 上报完整桶值。模型或时间变更时同时修正旧桶，必要时发送零值覆盖。游标、账本和待上报桶在本地一致持久化，服务端确认前保留待发送结果。只上传桶与采集状态，通过白名单跳过正文、项目名、路径、会话 ID、账号信息和凭据。

## 5 小时 / 周额度

| 实现 | 实际读取的数据 | 特性 |
| --- | --- | --- |
| usage-monitor v1.6.2 | 宿主内部 `RetrieveUserQuotaSummary` 的 `groups[].buckets[]` 为主，`GetUserStatus.clientModelConfigs[].quotaInfo` 补充分模型信息。无头 CLI / WSL 有 `agy -p "/usage" --output-format json` 回退，带缓存和失败冷却。[10][11][12] | 解析池、窗口、剩余比例及重置时间。内置分组适配覆盖 Ultra 的 Gemini 共享桶和部分 Pro 版本的 Argon / Carbon 独立桶。[12] |
| quota-monitor v0.3.1 | 从 Desktop 宿主发现信息和 CSRF 凭据接入同一个内部额度 RPC，按 `gemini-5h`、`gemini-weekly`、`3p-5h`、`3p-weekly` 等桶 ID 映射。[15] | 可显示宿主返回的百分比，依赖未公开的发现机制、认证和响应结构。[15][16] |
| quota-monitor v0.4.0 | 移除内部 RPC、`hub_*.json` 和 CSRF 读取。离线统计近 5h / 7d 本机事件，仅通过可选 `external_quota.json` 合并真实百分比和重置时间。[14][16] | 作者为减少接口失效与账号风控采用纯本地机制。该版本将历史 Argon 用量并入 Gemini。不同方案或版本的额度桶仍需依据上游实际返回识别。[12][16] |

官方文档确认 Gemini 和 Claude & GPT 等组各有 5 小时和周限窗口，且从 CLI v1.5.22 起提供 `agy usage --json`。文档称该命令与 `agy -p "/usage"` 同输出，使用 Gemini API key 登录时不可用。官方命令读取的是当前登录账号可见的额度。家庭成员共享的是订阅还是这两类实际限额池，仍需按成员实测核对。[17]

### Ubuntu VM 的 `QuotaProvider`

- **`AgyCliQuotaProvider` 默认启用。** 让探针服务以完成官方交互登录的 VM 用户运行。周期执行 `agy usage --json`，固定参数和空工作目录，无需 GUI。旧版本仅在明确启用兼容且确认 `/usage` 正常分派后使用 `agy -p "/usage" --output-format json`。使用 10–15 分钟单实例定时任务，设超时、输出体积上限和失败退避。登录错误需重新认证。失败期间保留最近有效快照和原始采集时间，在看板显示过期状态。官方命令会刷新额度，本轮未实测其后台行为。[11][17][18]
- **`ExternalFileQuotaProvider` 可选。** 读取探针用户拥有的本地 `external_quota.json`，映射 `buckets.gemini_5h`、`gemini_weekly`、`claude_gpt_5h`、`claude_gpt_weekly` 下的 `remainingPct` 与 `resetsAt`。由管理员或受支持数据源原子替换文件。本项目要求有效的 `updatedAt` 和新鲜度上限，拒收未来采集时间或已过重置的条目。该校验是本项目的约定。Xieduuu v0.4.0 实现读取可选重置时间，并过滤已有且过去的重置时间。[14]
- **归一化。** CLI JSON 兼容 `command.data.groups`、`data.groups` 和顶层 `groups` 三种封装，按 `groups[].buckets[]` 校验响应。使用显式 `window` 和已知桶 ID 匹配 5h / 7d，避免只凭倒计时推断周期。`remainingFraction` / `remaining_fraction` 乘 `100` 写百分比，`resetTime` / `reset_time` 解析 UTC。`1970-01-01T00:00:00Z` 归一为空。真实 `0%` 须与缺失、停用和仅返回计数的桶区分。usage-monitor 对部分 Proto3 响应用未来 `resetTime` 推断被省略的零值；本项目待耗尽样本证实后再为对应格式启用该规则。[11][12][17]
- **输出契约。** 每次有效观测按池生成 `quota_snapshots`，含 `captured_at`、`source_device_id`、`pool_name` 及 `remaining_5h_pct`、`reset_5h_at`、`remaining_7d_pct`、`reset_7d_at`。默认池名为 `Gemini` 和 `Claude & GPT`，上游明确返回独立池时保留其身份。[11][12] 日期以 provider 的观测时间为准，文件源使用 `updatedAt`。[14] 缺失窗口或缺重置时间时对应字段为空，两个窗口同获一份观测时写同一行。没有有效观测时只上报探针状态。VM 方案使用官方命令和可选文件，内部 RPC 保留为开源行为与风控对照。[16][17]

## 验证范围

- **macOS 本机已核实。** `antigravity-cli`、`antigravity`、`antigravity-ide` 三个会话根均存在，`antigravity-idea` 未见。CLI 找到 compact/full transcript、会话 DB 及 `.pbtxt`。在 66 条 CLI planner 记录中检查了结构，确认 `model`、`created_at`、`step_index`、`input_tokens`、`cache_read_tokens` 和 `output_tokens`，这批记录未见 `thinking_tokens`。Desktop 和 IDE 样本有旧版 `.pb`，未找到标准位置的 transcript 或逐会话 DB。Desktop 有 `.pbtxt` 及应用数据目录。IDE 未发现摘要库。
- **SQLite 本机已核实。** CLI 与 Desktop 摘要库均存在 WAL，确认 `conversation_summaries` 和 `conversation_parents` 的相关列。CLI 会话库样本存在 WAL，确认 `steps`、`gen_metadata`、`trajectory_meta`、`trajectory_metadata_blob` 和 `parent_references` 表。先把主库与 WAL 复制到私有临时目录，再对稳定副本以只读模式查询 schema，副本随即删除。会话 BLOB 数值语义与 `.pb` / `.pbtxt` 内容映射仍取自源码，未在本机解码实测。[6][7][19]
- **Windows、Linux 与额度待验证。** Windows 和 Linux 路径来自源码。Windows 真实写入期间的共享锁、WAL 更新及轮换需要回归测试。[6][8] 额度恢复后，在 Ubuntu VM 验证实际 JSON 封装、两个模型池各自的两个窗口、0% 与重置边界、空闲未启窗、断网和登录失效，并与官方客户端及其他家庭成员同期观测核对。[11][12][17] 在不同版本各取一次 JSONL / SQLite 双落盘样本，核对缓存与思考拆分以及每次调用去重。[5][6] 本轮未发起模型请求或额度探针请求。

## Sources

[1] https://github.com/yuhuan-dev/antigravity-usage-monitor
[2] https://github.com/Xieduuu/antigravity-quota-monitor
[3] https://github.com/yuhuan-dev/antigravity-usage-monitor/blob/d86dca4f21db59dad4310722b97b747d460d8268/sidecars/panel/backend/core/environment.mjs
[4] https://github.com/yuhuan-dev/antigravity-usage-monitor/blob/d86dca4f21db59dad4310722b97b747d460d8268/sidecars/panel/backend/core/paths.mjs
[5] https://github.com/yuhuan-dev/antigravity-usage-monitor/blob/d86dca4f21db59dad4310722b97b747d460d8268/sidecars/panel/backend/sources/transcript-fallback.mjs
[6] https://github.com/yuhuan-dev/antigravity-usage-monitor/blob/d86dca4f21db59dad4310722b97b747d460d8268/sidecars/panel/backend/storage/sqlite/native-trajectory.mjs
[7] https://github.com/yuhuan-dev/antigravity-usage-monitor/blob/d86dca4f21db59dad4310722b97b747d460d8268/sidecars/panel/backend/storage/sqlite/native-summary.mjs
[8] https://github.com/yuhuan-dev/antigravity-usage-monitor/blob/d86dca4f21db59dad4310722b97b747d460d8268/sidecars/panel/backend/storage/sqlite/client.mjs
[9] https://github.com/yuhuan-dev/antigravity-usage-monitor/blob/d86dca4f21db59dad4310722b97b747d460d8268/sidecars/panel/backend/usage/calculation.mjs
[10] https://github.com/yuhuan-dev/antigravity-usage-monitor/blob/d86dca4f21db59dad4310722b97b747d460d8268/sidecars/panel/backend/upstream/rpc.mjs
[11] https://github.com/yuhuan-dev/antigravity-usage-monitor/blob/d86dca4f21db59dad4310722b97b747d460d8268/sidecars/panel/backend/upstream/discovery.mjs
[12] https://github.com/yuhuan-dev/antigravity-usage-monitor/blob/d86dca4f21db59dad4310722b97b747d460d8268/sidecars/panel/backend/quota/pools.mjs
[13] https://github.com/yuhuan-dev/antigravity-usage-monitor/blob/d86dca4f21db59dad4310722b97b747d460d8268/sidecars/panel/backend/scanner/local-sources.mjs
[14] https://github.com/Xieduuu/antigravity-quota-monitor/blob/v0.4.0/server/data_engine.py
[15] https://github.com/Xieduuu/antigravity-quota-monitor/blob/v0.3.1/server/live_quota.py
[16] https://github.com/Xieduuu/antigravity-quota-monitor/releases/tag/v0.4.0
[17] https://antigravity.google/docs/cli/commands/usage
[18] https://antigravity.google/docs/cli/headless
[19] https://github.com/yuhuan-dev/antigravity-usage-monitor/blob/d86dca4f21db59dad4310722b97b747d460d8268/sidecars/panel/backend/storage/sqlite/native-metadata.mjs
[20] https://github.com/yuhuan-dev/antigravity-usage-monitor/blob/d86dca4f21db59dad4310722b97b747d460d8268/sidecars/panel/backend/metrics/model-steps.mjs
