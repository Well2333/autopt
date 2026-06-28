# autopt 平台化改造：存储 / 日志 / 向导 / 更新 / 分发 设计规范

> 日期：2026-06-29　状态：**待用户审阅**（审阅通过后转 writing-plans，再开分支非停顿执行）
> 范围：任务 #37–#46。本规范是「当前设计」，落地后相关部分并入 `docs/guidelines/`。

## 0. 背景与目标

把 autopt 从「单 SQLite + 嵌入式」形态，演进为「人类可读配置 + 可选观测库 + 文件日志 + 自更新 + 多平台 CDN 分发」的可发布形态。核心目标：
1. 配置外置为 `config.yaml`，db 基本退役；观测数据拆为可选独立库。
2. 引入成熟文件日志（logroller，本地时区日切 + xz 压缩 + 留存），统一现有两条日志线。
3. WebUI 加 setup wizard、版本/GitHub 信息、更新检测与一键自更新。
4. GitHub Actions 多平台单文件构建；二进制经 `Well2333/asset-mirror` + jsDelivr-gh 分发。
5. 瘦身二进制；cloudflared 改为运行时从 asset-mirror 拉取，不再可嵌入。

## 1. 存储架构重构（#39 #40 #38）

### 1.1 目标布局
| 数据 | 现状 | 改造后 |
|---|---|---|
| 配置 + 加密凭据 | `data/autopt.db` kv:config | **`data/config.yaml`**（`serde_yml`；凭据仍 AES-GCM 密文字段；`master.key` 单独存） |
| 观测样本 obs_* | `data/autopt.db` | **`data/observations.db`**（独立库，默认关，开启后无限保留） |
| audit 加/删记录 | `data/autopt.db` audit_log | **进程内内存计数器**（单次运行有效；明细走日志） |

全仓仅 4 处碰 `autopt.db`（config load/save、count_kind/recent_audit、count_obs/insert_obs）；三项迁走后 `autopt.db` 退役，`ConfigStore` 重构为 `ObsStore`（仅 observations.db、仅在启用时打开）。

### 1.2 config.yaml
- `serde_yml`（`serde_yaml` 已归档停维，改用维护中的 fork）。
- **仅启动时读**；WebUI 为唯一编辑入口。PUT 保存：**先把旧文件复制为 `config.yaml.bak`（只留一份）→ 原子写新文件（temp+rename）**。沿用现有 `config_gen` 去抖。
- **一次性迁移**：启动若发现 `autopt.db` 有 config 且无 `config.yaml` → 读出写成 yaml，并清除死 key `telemetry_anon_id`/`telemetry_last_ok`。仅迁移本地这台；项目未发布、不做通用迁移器。
- 新增配置段见 §10。

### 1.3 observations.db（实验性）
- `global.observation.enabled`，默认 `false`。关：不建库、`observe.rs` 直接 noop。开：建 `data/observations.db`、无限保留。
- 表 schema 沿用现 obs_torrent / obs_account。
- 开启入口在 setup wizard 的「特殊功能」步骤。文档显著标注**实验性、不保证有效**（§11 / README）。

### 1.4 audit 内存计数器
- 移除 `audit_log` 表。`AppState` 持 `AtomicU64 added / deleted`（或 RwLock 计数）。加/删时自增 + `tracing` 记一条明细（落日志 + WebUI 流）。
- 仪表盘「累计加 N / 删 M」改为**本次运行**计数，文案相应调整（不再宣称全历史）。`recent_audit` 接口由 WebUI 实时日志流替代（filter add/delete）。

## 2. 日志系统（#37）

### 2.1 选型
- **logroller**（tracing 原生集成、时区可配、每日轮转、自带 xz/gzip 压缩 + `max_keep_files` 留存）。**用其自带 xz**，不自搓压缩/删除。
- 栈：`tracing` + `tracing-subscriber`，挂三层 sink：① stdout（保留，env filter）② logroller 滚动文件 ③ 现有 in-memory broadcast（WebUI 实时流）。

### 2.2 行为
- 文件：`data/logs/autopt.log`，**按所选时区每日轮转**，旧文件 **xz 压缩**，**保留近 `log_keep_files` 个（默认 30）**，更旧删除（logroller 负责）。纯文本格式，行内时间戳按所选时区。
- **统一两条线**：`state.log(level,msg)` 内部改为同时 `tracing::event!`（按 level）→ 文件 + WebUI 同时拿到；46 处调用点不改。现有 7 处 `tracing::` 自动入文件。
- 留存为「保留 N 个压缩文件」单一计数模型（用户已确认接受，非「3 原始+30 压缩」两段式）。

### 2.3 可配项（config.yaml，见 §10）
`log_level`（默认 info）、`log_keep_files`（默认 30）、`log_compression`（默认 xz，可 gzip/none）、`log_timezone`（默认 `local`，可填固定偏移如 `+09:00`）。

## 3. Setup Wizard（#41）
- WebUI 内多步向导（复用 `Modal.svelte`），**可反复进入**：Sidebar 加「设置向导」入口。
- 首次运行（无 `config.yaml`）自动进入，替代单独的 obs 首启弹窗。
- 步骤：①站点账号(API Key) → ②下载器 → ③养号偏好/推荐（严格度、配额、容量/带宽 → 应用推荐） → ④特殊功能开关（obs 观测、代理、通知等）→ ⑤完成（写 config.yaml）。
- 每步可跳过/返回；最后一步落盘。

## 4. WebUI 元信息 + /api/meta（#42）
- 新增后端 `GET /api/meta` → `{ version, github_url, update: { available, latest? } }`。`version` 来自 `env!("CARGO_PKG_VERSION")`；`github_url` = `https://github.com/well2333/autopt`。
- Sidebar 展示版本号 + GitHub 链接；版本号处预留更新提示位（§5）。

## 5. 更新检测与自更新（#43）

### 5.1 检测
- 后端定期（或 `/api/meta` 触发、带缓存）查 `well2333/autopt` 的 GitHub Releases 最新 tag，`semver` 比对当前版本。有新版 → `/api/meta.update.available=true`。
- 前端：版本号处显示「有更新」提示（**不显示新版本号**）；点击触发更新。

### 5.2 自更新
- 来源：**asset-mirror via jsDelivr-gh**（§9）。按当前平台拉对应单文件二进制。
- **不做 sha256 校验**（用户决定）。二进制为**自签**（§8），不依赖官方签名。
- 替换：`self-replace` crate 处理跨平台原地替换（Windows 改名技巧）；替换后 re-exec 重启。
- **代理**：新增 `update` 代理 scope；更新/资源下载流量按此开关决定是否走代理（§10）。

## 6. cloudflared 外置（#43 关联，瘦身）
- 移除 `embed-cloudflared` feature 及相关 `rust-embed` 嵌入路径。
- `resolve_cloudflared()` 解析链改为：PATH → 数据目录已存在 → **从 asset-mirror（jsDelivr）下载对应平台 cloudflared 到数据目录**（走 `update` 代理 scope）。
- asset-mirror 存放各平台 cloudflared 二进制（§9）。收益：autopt 单文件永不含 ~30M cloudflared。

## 7. 构建瘦身（#44 一部分）
- 工作区 `[profile.release]`：`opt-level = "s"`、`lto = "fat"`、`codegen-units = 1`、`strip = true`、`panic = "abort"`。
- 不用 upx（杀软误报 + 启动开销）。
- 目标：单文件显著小于当前 18M，稳过 jsDelivr 50M/文件限制。

## 8. 代码签名（自签）
- Windows：CI 用自生成证书做 Authenticode 自签（**注意：自签不消除 SmartScreen 警告**，仅提供完整性标识）。
- macOS（arm64）：ad-hoc 自签（`codesign -s -`）以便本机执行；不做公证。
- 不购买/不使用官方证书。

## 9. asset-mirror 仓库布局 + jsDelivr（#44）
- 仓库 `Well2333/asset-mirror`（已存在，PUBLIC）。
- 布局（按 tag 不可变 + 路径分平台）：
  ```
  autopt/v<ver>/autopt-windows-x64.exe
  autopt/v<ver>/autopt-windows-arm64.exe
  autopt/v<ver>/autopt-linux-x64
  autopt/v<ver>/autopt-linux-arm64
  autopt/v<ver>/autopt-macos-arm64
  cloudflared/<os>-<arch>[.exe]
  ```
- jsDelivr：`https://cdn.jsdelivr.net/gh/Well2333/asset-mirror@<tag>/<path>`（tag 不可变、永久缓存；用版本 tag 避免 7 天分支缓存）。
- jsDelivr-gh 单文件 ~50M、无包级上限；autopt(<18M)/cloudflared(~30M) 均满足。

## 10. 配置 schema 变更（#39 关联 + 前端 types）
`GlobalConfig` 新增（均 `#[serde(default)]`，向后兼容）：
```
observation: { enabled: bool = false }
logging:     { level: "info", keep_files: 30, compression: "xz", timezone: "local" }
update:      { auto_check: bool = true }
```
`ProxyScopes` 新增 `update: bool`（更新 + asset-mirror 下载，含 cloudflared）。
前端 `types.ts` 同步加上述接口（与既有 `tuning` 一样原样往返）。

## 11. 文档整合（#46）
- 把 `docs/superpowers/specs/` 4 份迭代 spec 整合为「当前设计」永久参考，落 `docs/guidelines/`：
  - `architecture.md` ← `2026-06-26-autopt-design` + `2026-06-27-v2-account-centric`（原始+重构→当前三级架构）。
  - `selection-algorithm.md` ← `downloader-refresh-tiers` 选种部分 + `adaptive-templates-and-roi` 选种部分 + 反推魔力公式 + 代码 scoring/admission/relative_admission/tuning。
  - `refresh-tiers.md` ← **重写，仅描述数据分级刷新架构**；与选种重复的内容移入 `selection-algorithm.md`。
- 剔除已废（云端遥测/上报）。旧 specs 归档（移入 `specs/_archive/` 或删除）。
- 本规范（平台化改造）落地后，其稳定部分也并入对应 guideline。

## 12. 验证计划（§CLAUDE.md §7）
- 纯逻辑单测：迁移函数、计数器、日志配置解析、semver 比较、config.yaml 往返、obs 开关 noop。
- 真机冒烟：启动读 yaml、首启 wizard、日志落盘+轮转（手动调时区/触发轮转）、obs 开关建/不建库、/api/meta、更新检测（mock 一个高版本 tag）、cloudflared 拉取。
- CI：先在分支用 workflow_dispatch 跑通五平台构建产物，再接发版触发与 asset-mirror 推送。

## 13. 风险与执行顺序
1. 存储重构（config.yaml + obs 拆分 + audit 内存）→ 2. 日志系统 → 3. /api/meta + 元信息 → 4. wizard → 5. cloudflared 外置 + 瘦身 profile → 6. 更新检测/自更新 → 7. CI（建 well2333/autopt、跨仓库 PAT secret 推 asset-mirror）→ 8. 文档整合。
- **跨仓库推送**：CI 在 `well2333/autopt` 内需推 `Well2333/asset-mirror`，内置 `GITHUB_TOKEN` 不能跨仓库 → 我创建一个对 asset-mirror 有写权限的 PAT，`gh secret set` 存入 autopt 仓库（如 `ASSET_MIRROR_TOKEN`）。
- **远程写操作**（建 repo / push / 发 release）按 CLAUDE.md §3 在执行阶段进行；用户已授权上传到 well2333/autopt。
- 风险：jsDelivr 对新 tag 有缓存预热延迟（首次拉取可能慢）；self-replace 在 Windows 需重启生效；自签不消除 OS 警告（已知接受）。
