# agy-fam

面向 **Google AI Ultra 家庭共享** 场景的 Antigravity（`agy`）额度监控与多成员用量看板。

在统一的自托管 Web 看板中查看共享池的 **5h / 7d 剩余额度与重置倒计时**、**家庭分池用量与额度趋势**，以及按成员、模型、采集源和设备归因的 **Token 与等效美元费用**。

---

## 核心特性

- **共享池限额与趋势**：默认展示 Gemini，Claude & GPT 的实时额度可单独展开。切换额度池后，成员用量、个人明细与交互趋势图按所选池统计。
- **额度周期**：按探针上报的 5h / 7d 重置时间翻看历史轮次。中途补满会标在原周期内，累计消耗可超过 100%。「近 30 天」为滚动统计，与订阅账期无关。
- **多成员权限与隐私**：支持管理员切换「实名透明」或「仅区分自己 / 其他成员」模式；Argon2id 用户名密码登录 + 一次性激活链接；设备上报 Token 与 Web 登录凭证隔离。
- **零依赖跨平台采集器（`agy-agent`）**：单文件原生二进制（macOS / Windows / Linux），100% 只读本地存储，**不上传对话内容、代码路径或项目名**。
  - 默认采集：原生 `agy`（CLI / GUI，覆盖 Paseo）、Magpie（按成员 Google 邮箱过滤）、T3 Code（仅个人 OAuth）。
  - 可选采集：`--hermes-pilot`（独立展示，不混入家庭共享池）。
- **云控策略与静默自更新**：管理员可在 Web 设置页统一调整采集/探针周期、离线阈值及自动更新开关；客户端同步后自动无感升级。

---

## 看板统计口径

- 首页额度卡始终显示最近一次采集的余额。翻看历史时，以所选周期的时间和累计消耗为准。未开始消耗时，探针返回的重置时间可能持续后移，因此不为每次变化生成新周期。
- 疑似补满时，余额立即更新，累计消耗暂时保留上一次的数值，等下一次采样确认后再计入补满。
- 用量按 5 分钟归集。跨越周期边界的桶计入后一轮，不重复计算。探针离线时可能漏掉补满，缺少观测的周期只供参考。
- 等效容量按近期已结算的用量与额度降幅估计，5h 和 7d 分别计算。补满前后分段计量，例如剩余 20% 时补满、随后降到 70%，累计消耗为 110%。30 天等效容量由标准周容量折算，不代表实际获赠额度。

## 快速部署（Docker）

### 1. 启动服务端

使用预构建镜像 `ghcr.io/yuchenfei/agy-fam`（参考 [docker-compose.yml](docker-compose.yml)）：

```yaml
services:
  agy-fam:
    image: ghcr.io/yuchenfei/agy-fam:v0.5.2
    restart: unless-stopped
    ports:
      - "8080:8080"
    volumes:
      - "/mnt/user/appdata/agy-fam:/data"
    environment:
      PUBLIC_URL: "https://agy.example.com"
      ADMIN_NAME: "Admin"
```

启动后查看容器日志，首次初始化会自动输出管理员的一次性激活 Token（`ADMIN_WEB_TOKEN`）和设备上报 Token（`ADMIN_INGEST_TOKEN`）。打开 `PUBLIC_URL` 用激活 Token 登录即可完成用户名、密码和 Google 邮箱设置。

> 建议通过反向代理（如 Caddy / Nginx）提供 HTTPS；当 `PUBLIC_URL` 为 `https://` 时，会话 Cookie 自动启用 `Secure` 且允许客户端静默自动更新。

#### 环境变量

| 变量 | 默认值 | 说明 |
| :--- | :--- | :--- |
| `PUBLIC_URL` | `http://localhost:8080` | 浏览器与客户端访问的外部地址（用于生成安装命令和 Cookie 安全属性） |
| `DATA_DIR` | `data`（容器内 `/data`） | SQLite 数据库与分发目录的根目录 |
| `DATABASE_PATH` | `<DATA_DIR>/agy-fam.db` | SQLite 数据库路径（WAL 模式，备份直接复制单文件） |
| `BINARIES_DIR` | `<DATA_DIR>/binaries` | 客户端二进制与 `VERSION` 文件目录 |
| `BIND_ADDR` | `0.0.0.0:8080` | 监听地址 |
| `ADMIN_NAME` | `Admin` | 首次建库时的初始管理员名称 |
| `ADMIN_WEB_TOKEN` / `ADMIN_INGEST_TOKEN` | 自动生成 | 仅首次建库生效，留空则随机生成并打印到启动日志 |

### 2. 放置客户端分发包（用于一键安装与自动更新）

从 [GitHub Releases](https://github.com/yuchenfei/agy-fam/releases) 下载最新 `agent-v*` 版本的 5 端二进制与 `VERSION` 文件，放入宿主机的 `<数据目录>/binaries/`：

```text
binaries/
├── VERSION
├── agy-agent-linux-arm64
├── agy-agent-linux-x86_64
├── agy-agent-macos-arm64
├── agy-agent-macos-x86_64
└── agy-agent-windows-x86_64.exe
```

服务端会动态读取 `binaries/VERSION`（通过 `/healthz` 和同步响应下发），只有放置了更高版本的客户端包与 `VERSION` 后，成员设备才会触发自动更新。

---

## 成员接入与客户端使用

登录 Web 看板后，进入 **「设备接入」** 页面即可复制对应系统的安装命令：

- **macOS / Linux**：`curl -fsSL https://agy.example.com/install.sh | bash`
- **Windows (PowerShell)**：`irm https://agy.example.com/install.ps1 | iex`

安装后初始化并注册后台定时任务（Windows 使用无弹窗计划任务，macOS 使用 `launchd`，Linux 使用 `systemd --user`）：

```bash
# 普通成员设备（采集用量 + 注册定时同步）
agy-agent init --server https://agy.example.com --token <你的设备Token> --schedule

# 常在线节点（额外开启共享池额度探针）
agy-agent init --server https://agy.example.com --token <你的设备Token> --probe --schedule
```

### 常用命令

```bash
agy-agent status                          # 查看采集源、自动更新开关与最近同步状态
agy-agent sync                            # 立即执行一次手动同步
agy-agent config show                     # 查看当前配置（Token 自动脱敏）
agy-agent config set auto_update false    # 单机关闭静默自动更新
agy-agent config set schedule true        # 重新注册/刷新本机定时任务
agy-agent update [--check] [--force]      # 手动检查或更新客户端
agy-agent uninstall                       # 卸载定时任务并清理本地配置
```

---

## 升级说明

本项目将 **服务端/看板** 与 **客户端** 解耦发布：

- **升级服务端 / 前端（`v*`）**：更新 `docker-compose.yml` 中的镜像标签并重启容器即可，数据库自动无损迁移，**不会触发成员客户端更新**。
- **升级客户端（`agent-v*`）**：将新 Release 的五端二进制与 `VERSION` 覆盖到 `<数据目录>/binaries/`；已升级至 `v0.4.0+` 且开启自动更新的设备会在下一次定时同步后自动无感升级（升级前会执行 `--version` 自检防损坏）。

---

## 隐私与安全

- **零对话内容上传**：采集端仅上报按时间桶聚合的 Token、调用次数、模型名与来源标识。
- **只读不锁库**：读取本地 SQLite/WAL 时先完整快照到私有临时目录再以只读模式打开，不修改源库、不阻塞正在运行的 IDE / CLI。
- **HTTPS 自动更新保护**：静默自更新仅允许 `https://`（或本机回环地址），下载前校验版本并执行预检，失败自动冷却 1 小时且不影响正常用量上报。

---

## 开发与贡献

本地开发、代码规范与采集源逆向规格见 [AGENTS.md](AGENTS.md) 与 [docs/HANDOFF.md](docs/HANDOFF.md)。
