# autopt

基于 **Rust + WebUI** 的 PT 养种滚动更新工具：从 PT 站点（首期 m-team）按可配置规则筛选种子、自动加入下载器（qBittorrent），并在条件满足时回收种子+源文件，实现做种滚动更新、最大化上传收益。

> 当前设计（永久参考）见 [`docs/guidelines/`](docs/guidelines/)：[架构](docs/guidelines/architecture.md) · [选种算法](docs/guidelines/selection-algorithm.md) · [数据分级刷新](docs/guidelines/refresh-tiers.md)。

## 特性

- **m-team 官方 API**（`x-api-key`），站点经 `SiteAdapter` 抽象，可扩展多站。
- **规则引擎（结构化 + Rhai 逃生舱）**：所有字段冗余暴露；WebUI 内置字段参考、使用说明、可复制的 AI 提示词模板、干跑预览。
- **下载器**：qBittorrent（Web API v2），支持多实例。（Transmission 因 RPC 无 per-file 可用性/force-start/share-limits，能力缺口过大已移除；`Downloader` trait 抽象保留以便未来接入新后端。）
- **无状态 / 单一事实源**：运行态事实源为下载器 + 站点 API；仅保留可丢弃的内存分级缓存（速度/列表/站点 seeders 等），管理元数据寄存于下载器标签；配置存人类可读的 `config.yaml`（凭据明文内嵌，请自行保护数据目录权限），审计计数仅在内存。
- **文件日志**：`tracing` → logroller，按所选时区**每日轮转 + xz 压缩**、保留近 N 个；等级/留存数/压缩格式/时区均可配；同时输出 stdout 与 WebUI 实时流。
- **自更新**：检测 GitHub 新版本，WebUI 一键下载（asset-mirror + jsDelivr 镜像，国内可达）并原地替换重启；更新流量可选走代理。
- **本地观测（实验性，默认关）**：开启后每小时把在管种/账号的**数值快照**（人数/体积/free/实际产出/魔力等，**不含种子名/用户名/IP/凭据**）写入独立 `data/observations.db`、长期保留、**绝不外发**，供日后用数据（含 AI）复盘选种并微调偏好。**不保证有效**。用法、数据表结构与 AI 分析提示词模板见 [`docs/guidelines/observation.md`](docs/guidelines/observation.md)。
- **管理护栏**：`by_tag`(默认) / `by_path` / `by_tag_and_path` / `off`；可手动「一键接管」当前站点 tracker 命中的现有种子（带警告）。
- **PT 收益经济学回收 + 滚动替换**：上传量 × 魔力值价值评分（权重可配 + Rhai 钩子覆盖），可配回收时机/淘汰粒度/HnR 守卫。**容量满时自动以旧换新**——删除已满足 H&R 义务的低价值/低速种子（含源文件），换入更优新种；做种位（如 m-team 50 槽）只折扣评分、不再硬挡加种，种子按上传价值持续轮替。**真实删除受 HnR 守卫 + 保留规则双重保护**；账号级「🧪 模拟运行测试」可先预览本轮将加/将删什么（不实际执行）。
- **出站通知**（可插拔多渠道）：Telegram / 通用 Webhook / Bark / ntfy / 邮件 SMTP；按事件类型（接管/加种/回收/错误/摘要等）配置开关、路由、最低 severity 与 `{占位符}` 自定义模板；WebUI 可编辑并「发送测试」。token/密码明文落库（请自行保护数据目录权限）。
- **Telegram 增强**：配对（2FA 式生成验证码 → 在 bot 内回发即自动获取 chat_id）；`/tunnel` 指令用内置 **cloudflared** 生成临时外网访问链接（限时、白名单）；支持**自定义第三方 Bot API 基址**（api.telegram.org 不可达时）。
- **代理（按范围可选）**：HTTP/SOCKS5 代理，用户自选生效范围（Telegram / PT 站点 / 下载器 / Webhook / Bark / ntfy）。
- **WebUI**：精美、响应式、移动端适配；REST + SSE 实时日志。单一二进制（前端 `rust-embed` 嵌入）。

> **cloudflared 按需下载**（不再内置以缩小体积）：首次用 `/tunnel` 时按平台从 asset-mirror（jsDelivr 镜像）下载到数据目录。也可自带：设 `AUTOPT_CLOUDFLARED=/path/to/cloudflared`，或把 `cloudflared` 放到数据目录 / 与 `autopt` 同目录。下载是否走代理由「更新」代理范围控制。

## 构建

```bash
# 前端（需 bun 或 node）
cd web && bun install && bun run build && cd ..
# 后端（前端产物会被嵌入二进制）
cargo build --release
```

## 运行

```bash
# 数据目录存放 config.yaml、logs/、(可选)observations.db
AUTOPT_DATA_DIR=./data ./target/release/autopt   # 默认仅监听 127.0.0.1:18723（更安全）
# 首次启动会生成「访问令牌」并打印在日志里（也存于 config.yaml 的 global.api_token）
# 打开 http://localhost:18723 —— 先输入该令牌登录，再进入「设置向导」引导配置；之后可在侧边栏重新进入
```

首次运行（无 `config.yaml`）自动弹出**设置向导**，分步引导配置站点账号 / 下载器 / 养号偏好 / 特殊功能（含本地观测、代理）；向导可随时从侧边栏重新进入。

### 数据目录布局

| 路径 | 说明 |
|------|------|
| `config.yaml` | 配置（人类可读；凭据**明文**内嵌——请自行保护数据目录权限）。仅启动时读、WebUI 为唯一编辑入口；保存前自动备份为 `config.yaml.bak` |
| `logs/autopt.log` | 文件日志（每日轮转、旧文件 xz 压缩、保留近 N 个） |
| `observations.db` | 本地观测库（**仅开启实验功能时**才创建） |

### 环境变量

| 变量 | 说明 | 默认 |
|------|------|------|
| `AUTOPT_ADDR` | 监听地址（默认仅本机；容器内对外可达需设 `0.0.0.0:18723`，Docker 镜像已设） | `127.0.0.1:18723` |
| `AUTOPT_DATA_DIR` | 数据目录 | `data` |
| `AUTOPT_WEB_DIR` | 从磁盘提供前端（开发热更）；不设则用嵌入资源 | 嵌入 |
| `AUTOPT_CLOUDFLARED` | 指定 cloudflared 路径（否则按需从镜像下载） | — |
| `RUST_LOG` | 覆盖日志等级过滤（否则用 config.yaml 的 `logging.level`） | — |
| 首次播种（可选） | `MTEAM_API_KEY` / `QBIT_URL` `QBIT_USER` `QBIT_PASS` / `AUTOPT_CAP_BYTES` | — |

> 凭据（API Key、下载器密码）以**明文**内嵌于 `config.yaml`（不加密、无 `master.key`）——请自行保护数据目录访问权限；WebUI 始终只回显 `has_*` 标记、不外泄明文，日志默认脱敏。**绝不**把凭据写入仓库。
>
> **访问令牌（鉴权）**：所有 `/api/*`（除健康检查）需携带 `global.api_token`。令牌为空时启动**自动生成**并写回 `config.yaml`、打印到日志；WebUI 首次打开需输入它（存浏览器本地，登录态）。想更换：改 `config.yaml` 里的 `api_token`（或删掉后重启自动重生成）。默认只监听 `127.0.0.1` 且不启用 CORS，配合令牌共同防止局域网/浏览器越权访问；经 SSH 端口转发或 cloudflared 访问均走 localhost，不受影响。

## 磁盘空间与部署

磁盘空间**默认取下载器上报**——Docker 内或受权限管控的系统**无需挂载下载目录**，只需挂载数据卷。仅当选用「本地 statvfs / 固定配额」来源时才需暴露对应挂载点。

```bash
docker build -t autopt .
docker run -d --name autopt -p 18723:18723 -v $PWD/data:/data \
  -e AUTOPT_DATA_DIR=/data autopt
```

## 安全

- **回收/滚动替换会真实删除**已满足 H&R 的低价值种子+源文件（受 HnR 守卫与保留规则保护，不会因换新而违规）。上线前用账号级「🧪 模拟运行测试」预览将加/将删清单确认无误。**保留规则命中的种子永不被删**。
- 管理护栏默认 `by_tag`：只管理由 autopt 打标签的种子，绝不动手动添加的种子；切到 `off` 会有显著警告。

## 开发

```bash
cargo test            # 纯逻辑单元测试
cd web && bun run dev  # 前端开发服务器（代理 /api 到 :18723）
```

模块：`crates/core`（模型/规则/评分/准入/护栏，纯逻辑）、`crates/site`（站点）、`crates/downloader`（下载器）、`crates/app`（编排 + HTTP + 嵌入前端）、`web`（Svelte SPA）。
