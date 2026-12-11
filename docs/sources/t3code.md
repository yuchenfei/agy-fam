---
source: t3code
verification: inferred-from-oss
---

# T3 Code 用量采集规格

## 路径与配置

macOS、Windows 和 Linux 共用以下默认路径，`~` 表示当前用户的主目录。[1][5][6]

```text
${T3CODE_HOME:-~/.t3}/userdata/providers/antigravity/<sha256(instanceId)>/antigravity-acp/conversations/*.db
```

`<sha256(instanceId)>` 是 provider 实例 ID 的 SHA-256 十六进制摘要。上游每个实例使用独立目录，并从 `antigravity-acp/conversations/` 发现 SQLite 会话库。[2][3][4]

默认启用采集。有自定义数据根目录时，执行 `agy-agent config set t3_home <路径>`，传入包含 `userdata` 的目录。

## 认证与归属

- 仅纳入同一实例 `antigravity-acp/settings.json` 中 `auth.type == "oauth-personal"` 的会话库。自动跳过 `gemini-api-key`、`oauth-business` 和 `agent-platform`。[2]
- `t3code` 仅统计上述 T3 Code 实例目录中的请求，与原生 [`agy`](agy.md) 的本地记录及 [Magpie](magpie.md) 的网关请求零重叠。上游 T3 Code 的用量视图也可扫描原生目录。[3]
- 同一设备若有多个 `oauth-personal` 账号，profile 路径和 `settings.json` 的认证字段均不提供明文邮箱，无法按成员绑定的 Google 邮箱区分这些实例。同一设备下符合条件的实例用量按设备归属聚合。[2]

来源路径和认证字段依据上游源码推断，尚未以真实本机会话库验证。

Sources:
[1] https://github.com/pingdotgg/t3code/blob/9077b8374bb4c98568042239f2dec4fe78589396/apps/server/src/config.ts
[2] https://github.com/pingdotgg/t3code/blob/9077b8374bb4c98568042239f2dec4fe78589396/apps/server/src/provider/antigravityAuthSupport.ts
[3] https://github.com/pingdotgg/t3code/blob/9077b8374bb4c98568042239f2dec4fe78589396/apps/server/src/provider/Drivers/AntigravityUsage.ts
[4] https://github.com/pingdotgg/t3code/blob/9077b8374bb4c98568042239f2dec4fe78589396/apps/server/src/provider/Drivers/antigravityUsageReader.ts
[5] https://github.com/pingdotgg/t3code/blob/9077b8374bb4c98568042239f2dec4fe78589396/apps/server/src/cli/config.ts
[6] https://github.com/pingdotgg/t3code/blob/9077b8374bb4c98568042239f2dec4fe78589396/apps/server/src/os-jank.ts
