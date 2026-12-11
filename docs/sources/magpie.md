---
source: magpie
verification: verified-local
---

# Magpie 用量采集规格

## 路径与配置

默认启用，按平台只读探测 `usage.jsonl`。

| 平台 | 默认路径 |
| --- | --- |
| macOS / Linux | 优先 `$XDG_CONFIG_HOME/magpie/usage.jsonl`，回退到 `~/.config/magpie/usage.jsonl` |
| Windows | `%APPDATA%\magpie\usage.jsonl` |

| 覆盖项 | 用途 |
| --- | --- |
| `agy-agent config set magpie_usage <path>` | 指定 `usage.jsonl` 路径，优先于默认探测 |
| `agy-agent config set magpie_accounts <accounts>` | 为 `providerAccount` 配置本机账号允许列表 |

## `usage.jsonl` 字段映射

| 字段 | 采集用途 |
| --- | --- |
| `t` | RFC 3339 时间戳，转换为 UTC 后向下对齐到 `bucket_start` |
| `provider` | 仅采集 `agy-cli`、`agy-tui`，统一以 `magpie` 为分桶 `source` |
| `model` | 分桶 `model` |
| `source` | 记录来源，要求 `source != "log"` |
| `providerAccount` | 本机账号归属过滤，上报仅包含聚合桶 |
| `in` | `input_tokens`（未命中缓存的输入量） |
| `out` | `output_tokens` |
| `cache_read` | `cached_tokens` |
| `cache_write` | 缓存写入量，`usage_buckets` 无独立列 |
| `reasoning` | `thinking_tokens` |

## 去重边界

| 采集源 | 用量范围 |
| --- | --- |
| `magpie` | `provider ∈ {"agy-cli", "agy-tui"}` 且 `source != "log"`，只计 Magpie 网关流量 |
| [`agy`](agy.md) | 原生 Antigravity 本地记录，包括 `~/.gemini/antigravity-cli` 下的原生 CLI 记录 |
| [`hermes-pilot`](hermes.md) | Hermes 的 `google-ai-ultra` OAuth 试点用量 |

三路采集范围零重叠。排除 `source = "log"` 的日志回填记录，避免重复计入原生用量。

## 账号过滤（方案 A）

服务端通过上报响应的 `sync_policy.google_email` 下发成员绑定的 Google 邮箱。

| `providerAccount` | 纳入条件 |
| --- | --- |
| 邮箱 | 必须与 `sync_policy.google_email` 严格匹配 |
| 非邮箱标签（如旧版 `agy-tui` 默认标签） | 未配置 `magpie_accounts` 时默认放行，已配置时匹配允许列表 |

在 Magpie 中将 `agy-tui` 账号名改为对应的 Google 邮箱（示例 `alice@example.com`），新记录即可按邮箱精确隔离。

## 已知边界

- `tool_handoff` 的 `in=0, out=0, cache_read=1` 是防重复计费占位。
- 客户端中断（499）或收到 429 时可能缺少最终 SSE usage chunk，实测用量误差约 0.6%。
