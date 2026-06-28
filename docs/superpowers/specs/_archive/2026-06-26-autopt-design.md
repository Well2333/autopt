> **已归档（历史草案）**：本文已被一级规范取代，当前架构以 `docs/guidelines/architecture.md` 为准
> （选种见 `docs/guidelines/selection-algorithm.md`、分级刷新见 `docs/guidelines/refresh-tiers.md`）。

# autopt 设计规范（Design Spec）

- **日期**：2026-06-26
- **状态**：草案（已与用户逐节确认核心方向；待用户复核后进入实现计划）
- **作者**：用户 + Claude（brainstorming 协作）

## 1. 背景与目标

构建一个基于 **Rust + WebUI** 的自托管程序 `autopt`，自动化 PT 站点的「养种 / 滚动更新」以最大化上传收益：

1. 从 PT 站点拉取种子，按可配置规则筛选（free / 剩余 free 时间、大小、发布时间、做种人数、下载人数、磁盘剩余 / 配额等）。
2. 把符合条件的种子自动加入指定下载器（首期支持 **qBittorrent** 与 **Transmission**）。
3. 在满足条件时删除种子并移除源文件，实现做种的滚动更新（rolling update）。

首期站点仅需 **m-team**，但站点接入做成可扩展抽象，便于后续加站。

### 非目标（YAGNI）

- 不做影视刮削 / 媒体库管理（那是 MoviePilot 的领域）。
- 不做辅种（cross-seed / 已有种子反查辅种），首期只做「发现并养新种」。
- 首期不做多用户 / 权限系统，假定单一运维者本地访问。
- 不做下载器自身的安装与管理，只通过其 API 协作。

## 2. 总体架构

```
┌─────────────────────────────────────────────────────────┐
│  WebUI (嵌入式 JS SPA)  ←REST + SSE 实时推送→  axum HTTP  │
├─────────────────────────────────────────────────────────┤
│  应用编排层 (Orchestrator / 调度循环)                      │
│   ├─ ScanJob：拉站点种子列表（节流）                       │
│   ├─ FilterJob：规则引擎筛选 + 准入(磁盘/配额)校验          │
│   ├─ DownloadJob：genDlToken → 取 .torrent → 喂下载器       │
│   ├─ MonitorJob：同步做种状态 / 上传量 / 分享率 / 时长       │
│   └─ ReclaimJob：滚动删除（保留规则 + 空间压力 + HnR 守卫） │
├──────────────┬──────────────┬───────────────┬────────────┤
│ SiteAdapter  │  RuleEngine  │   Downloader  │  Storage   │
│ (trait)      │ (结构化+Rhai)│   (trait)     │  (trait)   │
│  └ MTeam     │              │  ├ qBittorrent│ ├ 下载器上报│
│  └ (future…) │              │  └ Transmission│ ├ 本地statvfs│
│              │              │               │ └ 固定配额  │
├──────────────┴──────────────┴───────────────┴────────────┤
│  事实源（运行态，实时查询、不缓存）：站点 API + 下载器        │
│  持久层（仅配置）：站点/下载器/存储池/规则/偏好 + 加密凭据     │
└─────────────────────────────────────────────────────────┘
```

每个 trait 单一职责、可独立测试；上层编排只依赖抽象，不依赖具体实现（CLAUDE.md §9）。可选能力（如某下载器不支持上报空间）走「可选注入」降级。

## 2.1 无状态 / 单一事实源原则（核心约束）

autopt 设计为**近乎无状态**的编排器，不缓存随时会过时的运行态数据：

- **事实源唯一**：种子的运行态（是否在管、做种状态、累计上传、分享率、做种时长、保存路径、可用空间）一律**每轮实时查下载器**；种子的站点态（free/折扣、剩余 free、做种/下载人数、体积、发布时间）一律**实时查站点 API**。二者都不落本地缓存，杜绝缓存与现实漂移。
- **元数据寄存于下载器，而非本地台账**：autopt 用下载器自身的 **tag/label/category（或 `by_path` 模式下的保存子路径）** 携带管理元数据 —— `autopt`、`autopt:<site>`、`tid:<站点种子ID>`。于是「我管了哪些种子、它们对应站点哪个种子」从下载器即可重建，**无需本地台账**。
- **仅持久化配置**：唯一落盘的是用户**配置**（站点/下载器/存储池/规则/偏好）与**加密凭据**——这些是用户意图、不会「过时」，不是运行态缓存。
- **可丢弃的瞬态**：限频器令牌、近期上传速率采样、单轮工作集等只存**进程内存**，重启即重建（速率类降级用下载器的瞬时 `upspeed`）。
- 好处：进程随时可重启/迁移、无脏数据、行为可预测；代价是每轮多几次本地下载器查询（廉价）与对站点 API 的查询受限频约束（见 §12，搜索本就要查、`genDlToken` 仅在新加种时调）。

## 3. 核心抽象接口

接口签名为设计意图示意，实现期可微调。所有外部 I/O 方法为 `async`，返回统一 `Result<_, AppError>`。

### 3.1 `SiteAdapter`（站点接入）

```text
trait SiteAdapter {
    fn id() -> &str;                      // "mteam"
    fn capabilities() -> SiteCapabilities; // 支持哪些筛选/分区/限频参数
    async fn search(query: SearchQuery) -> Page<RawTorrent>;
    async fn gen_download(torrent_id) -> DownloadSource; // url 或 bytes
    async fn profile() -> Option<UserStats>;             // 上传/下载/分享率/魔力
}
```

- 每个 adapter 负责把站点专有响应**规范化**为统一 `RawTorrent`，并把站点特有但未建模的字段放进 `site_extra: Map<String, Value>`（冗余暴露，见 §7）。
- adapter 自带**限频器**（令牌桶），保护账号（见 §12）。

### 3.2 `Downloader`（下载器）

```text
trait Downloader {
    async fn add(source: DownloadSource, opts: AddOpts) -> Result<InfoHash>;
    async fn list(filter: Option<Tag>) -> Vec<DlTorrent>;
    async fn status(hash) -> Option<DlTorrent>;
    async fn delete(hash, delete_files: bool) -> Result<()>;
    async fn free_space(path) -> Option<u64>; // 可选能力
}
```

`AddOpts` 含保存路径、分类/标签（强制打 `autopt` 标签，见 §8）、是否暂停、限速等。

### 3.3 `Storage`（空间来源）

```text
trait Storage {
    async fn available(pool) -> u64;  // 字节
    fn capacity_cap(pool) -> Option<u64>; // 配额上限
}
```

来源三选一/可混：①**下载器 API 上报（默认，推荐）** ②本机 `statvfs` ③固定配额。
**默认走「下载器上报」**——Docker 内运行或受权限/路径管控的系统**无需挂载下载目录**，直接用下载器 `free_space` 即可；仅当下载器不支持上报、或需对某挂载点单独限额时才用 `statvfs` / 固定配额。

### 3.4 `RuleEngine`

```text
trait RuleEngine {
    fn evaluate(ctx: &TorrentView, rules: &RuleSet) -> Decision; // Admit/Reject + 命中原因
    fn evaluate_retention(ctx: &ManagedView, rules) -> Retention; // Keep/Reclaim + 原因
}
```

## 4. 数据模型

### 4.1 `TorrentView`（喂给规则引擎的扁平上下文）

把站点字段**全量映射**，外加派生字段，即使当前规则未用到也先暴露（用户明确要求的冗余接口）。

| 字段 | 来源 | 说明 |
|------|------|------|
| `id` / `name` / `small_descr` | m-team | |
| `size_bytes` / `size_gb` | size | 派生 GB |
| `created_at` / `age_secs` | createdDate | 派生时龄 |
| `seeders` / `leechers` / `completed` | status | |
| `seeder_leecher_ratio` | 派生 | |
| `discount` (枚举) / `is_free` | status.discount | FREE/2XFREE→free |
| `free_remaining_secs` | discountEndTime | 派生剩余 free 时长 |
| `category` / `labels[]` | m-team | 站点分区/标签 |
| `topping_level` | status | 置顶 |
| `imdb` / `douban` / 其它 | site_extra | 冗余原始字段 |
| `site_id` | adapter | "mteam" |

### 4.2 `ManagedView`（**每轮实时构建，不持久化**）

不设本地台账。回收/监控所需的「在管种子」视图，每轮由下载器实时列表 + 其标签/路径携带的元数据 + （必要时）站点 API 现查，**即时拼装**而成：

| 字段 | 实时来源 |
|------|---------|
| `info_hash` / `name` / `size` / `save_path` | 下载器列表 |
| `site_id` / `torrent_id` | 下载器 tag/label（`autopt:<site>` / `tid:<id>`）或 `by_path` 子路径 |
| `state`（downloading/seeding/…） | 下载器实时状态（不再自维护状态机） |
| `uploaded_bytes` / `ratio` / `upload_speed` | 下载器实时字段 |
| `seeding_secs` | 下载器（`secondsSeeding`/`seedingTime`） |
| `min_seed_secs`（目标） | 来自**配置/规则**，非每种存储 |
| `hnr_satisfied` | 现算：`seeding_secs ≥ min_seed_secs` 且 `ratio ≥` 目标 |
| `discount` / `free_remaining_secs` / `seeders` / `leechers` | 站点 API 现查（受限频，按需/批量、可设最小复查间隔） |

派生字段：`upload_per_gb`、`idle_secs`、`value`（§18）等，均由上述实时量算出。**重启不丢任何"状态"**——状态本就在下载器与站点里。处理流转（候选→已加种→回收）只是单轮内的内存编排，不落盘。

## 5. 滚动更新流水线（Jobs）

各 Job 由内置调度循环按可配置间隔触发；**不依赖本地状态**——每轮从下载器 + 站点 API 现取事实，无需跨轮台账。

1. **ScanJob**：调 `SiteAdapter::search` 拉列表（节流），归一化为 `TorrentView`。**去重靠下载器**：先读下载器内 autopt 管理集的 `tid:<id>` 标签（及 info_hash），已在管的站点种子本轮跳过——无需本地「已处理」记录。
2. **FilterJob**：对每个候选跑 `RuleEngine::evaluate` → 通过者再过**准入校验**（§10，可用空间/在途占用均现查下载器）。仅在内存中标记为本轮「待加种」，不落盘。
3. **DownloadJob**：对待加种候选调 `gen_download` 拿 `.torrent`/直链（再次节流），调 `Downloader::add`，**强制写入管理元数据标签**（`autopt`、`autopt:<site>`、`tid:<id>`；`by_path` 模式则落到约定保存子路径）。加种成功后，这条「状态」即由下载器承载。
4. **MonitorJob**：周期性 `Downloader::list/status` 实时读取上传量/分享率/做种时长，用于展示与回收判定；**不写回任何本地副本**。HnR 是否达标、是否可回收，均按当轮实时值现算。
5. **ReclaimJob**：对 `Seeding` 跑 `evaluate_retention`：
   - 触发器（用户已选，且可经规则扩展）：**磁盘空间压力**（LRU/低收益优先）、**Free 到期**、**做种人数过多/上传枯竭**、**做种条件已满足**。
   - 候选**价值评分**与排序见 §18；回收**时机/粒度/防抖等用户偏好**见 §19。
   - **HnR 守卫（硬约束）**：未满足 `min_seed_secs` 或目标分享率的种子默认**禁止删除**；空间告急也仅告警，是否突破由配置 `allow_break_hnr` 决定。
   - 命中即本轮直接调 `Downloader::delete(delete_files=true)` 移除种子 + 源文件；回收原因写入**可选审计事件日志**（见 §14，仅记「发生过什么」，非运行态缓存）。删除后该种子自然从下载器消失，下一轮 `ManagedView` 不再含它。

**安全护栏**：所有删除/管理操作只作用于 §8 `management_scope` 圈定的集合（默认 `autopt` 标签）；删除前用下载器**实时列表**复核归属，绝不触碰用户手动添加的种子。

## 6. 规则引擎（方案 C：混合）

- **结构化层**：`RuleSet` = 多组 `Condition`（`field op value`）以 AND/OR 组合，作为**配置**持久化（小型配置库）、WebUI 可视化编辑、可静态校验。支持准入规则集与保留(回收)规则集两类。
- **Rhai 逃生舱**：每条规则可选挂一个 Rhai 表达式，输入是**扁平化的 `TorrentView`/`ManagedView` 上下文**（§4 全字段 + `site_extra` 映射），返回 bool。Rhai 沙箱化、无文件/网络访问、设求值超时与操作数上限，防失控。
- **求值流程**：结构化条件与可选 Rhai 表达式同为布尔，按规则配置合取/析取得出 `Decision`，附「命中原因」用于 UI 与日志可解释性。
- 字段命名稳定、文档化（见 §9 文档要求），新增派生字段只增不改名，保证用户脚本向后兼容。

## 7. 字段冗余暴露原则

规则上下文一次性暴露：①所有已建模字段 ②派生字段 ③`site_extra` 里的站点原始字段。新增站点字段优先进 `site_extra`，成熟后再提升为一等字段。目的：用户写 Rhai 时「想得到的都能拿到」。

## 8. 管理隔离护栏 + 分类 / 标签策略

**管理隔离护栏**决定 autopt 的 list/delete/reclaim **作用于哪些种子**，防止误删用户手动添加的种子。做成**可配置策略**（`management_scope`）：

| 策略 | 含义 | 备注 |
|------|------|------|
| `by_tag`（**默认**） | 只管理带统一标签 `autopt` 的种子 | 注入时强制打标签；最安全、与下载器内其它工具/手动种子物理隔离 |
| `by_path` | 只管理保存路径在指定目录（前缀）下的种子 | 适合标签语义弱或不便打标签的场景；按 `save_path` 前缀匹配 |
| `off` | 管理下载器内全部种子（无隔离护栏） | **危险**，仅在专用于 autopt 的下载器使用；开启需 WebUI 二次显式确认，并在仪表盘常驻醒目告警 |

可叠加：`by_tag` + `by_path` 取交集会更严格。无论何种策略，**删除前再次核验种子确属 autopt 管理范围**（与下载器**实时列表**对账），双保险。

**接管已有种子（仅 `by_tag` 模式）**：默认情况下 autopt 只管理由它自己加种、已打 `autopt` 标签的种子；下载器里你手动添加的存量种子不受影响。提供两种把存量种子纳入管理的方式，**均会给这些种子补打 `autopt` 标签并自此纳管，操作前必须显式警告**：

| 方式 | 触发 | 行为 | 默认 |
|------|------|------|------|
| **首次自动接管**（`adopt_existing_on_first_attach`） | 某下载器**刚被添加**、且其中**没有任何一个种子带 `autopt` 标签** | 视作「这台下载器整体托管给 autopt」，自动给其**全部现有种子**打标签并纳管 | **关**（开启时弹警告说明：会接管该下载器内所有现存种子，回收策略将作用于它们） |
| **手动一键接管**（每个下载器一个独立按钮） | 用户在该下载器卡片上点击「接管全部现有种子」 | 立即给该下载器内**全部现有种子**打标签并纳管 | —（点击时弹二次确认警告） |

—— 仅「首次」判定依赖「无任何 `autopt` 标签」这一信号，避免对已在使用 autopt 的下载器重复全量接管；手动按钮则不限次数、随时可补纳新出现的存量种子。接管只补标签、不改动种子数据本身；纳管后这些种子同样进入 §18/§19 的回收评分（含 dry-run 保护与 HnR 守卫）。

**标签 / 分类策略**：
- **注入时强制标签**（`by_tag` 模式）：`autopt`（总隔离标签）+ `autopt:<site>`（如 `autopt:mteam`）+ 可选 `autopt:free` 等动态标签。
- **差异化策略**：规则可读站点 `category`/`labels` 做分区差异化（如某分区设更长 `min_seed_secs`、或仅在某分区养种）。
- **下载器映射**：qBittorrent 用 `category` + `tags`；Transmission 无原生 tag，用 `labels` 字段承载（RPC 支持 `labels`）。`by_path` 模式不依赖标签能力，对两者一致。

## 9. 多站点扩展能力（含文档要求）

- 站点经 `SiteAdapter` trait 接入；`SiteRegistry` 按配置装配启用的站点（认证方式、base url、限频、默认分区）。首期只实现 `MTeamAdapter`。
- 归一化契约：adapter 把站点响应映射到 `RawTorrent`/`TorrentView`，未建模字段进 `site_extra`。
- **文档要求（与代码同提交，CLAUDE.md §6）**：
  - 每接入一个站点，新增 `docs/sites/<site>.md`：端点、认证、字段映射、限频、坑点。首期产出 `docs/sites/mteam.md`。
  - 一份 `docs/guidelines/site-adapter.md`：编写新 adapter 的步骤与归一化约定（一级规范）。

## 10. 磁盘 / 配额准入

「存储池(StoragePool)」抽象，来源可配（§3.3）。准入判定：

```
projected_free = available(pool) - 在途下载占用（下载器中未完成种子的剩余字节，现查）
admit 当且仅当 projected_free - 候选大小 >= reserve_threshold(pool)
且（若配了 capacity_cap）已用 + 候选 <= capacity_cap
```

空间不足时不准入；ReclaimJob 的空间压力触发器据此回收腾位。

## 11. 下载器适配细节

- **qBittorrent**：Web API v2，登录拿 SID cookie；`torrents/add`（url 或文件 + category + tags + savepath + paused）、`torrents/info`、`torrents/delete(deleteFiles)`、`sync/maindata` 或 `app/preferences` 取空间。
- **Transmission**：RPC，处理 `409 + X-Transmission-Session-Id` 握手；`torrent-add`、`torrent-get`（含 `uploadedEver`、`percentDone`、`labels`、`downloadDir`）、`torrent-remove(delete-local-data)`、`session-stats`/`free-space` 取空间。
- 支持多实例；准入时按规则/轮询/容量选择目标下载器。

## 12. 安全与凭据

- **m-team API Key**：存于本地 `secrets/mteam.api.key`（`0600`，已被 `.gitignore` 排除）。**绝不入库、绝不上传云端、绝不写入会提交的文档**。运行期从该文件或环境变量读取。
- **运行期凭据加密**：下载器密码、API Key 等用 **AES-GCM** 加密落小型配置库（SQLite）；主密钥取自环境变量 `AUTOPT_SECRET`，缺省则自动生成 `0600` 密钥文件。
- **限频保账号**：每站点令牌桶限流（搜索 + genDlToken 分别限），可配 QPS / 每分钟上限；指数退避处理 429/限频；规划期不真实调用 API。
- 日志默认脱敏，不打印 Key / 密码 / 下载直链 token。

## 13. WebUI 与 API 面

- 仪表盘：当前上传量/分享率/魔力（站点 API 实时）、各存储池空间水位与在管种子数/上传贡献（下载器实时）；历史趋势依赖**可选审计事件日志**（未开启则只显示当前值）。
- 在管种子（下载器实时）：状态、上传贡献、命中规则；可手动「保护(免回收)」（打 `autopt:protected` 标签）或「立即删除」。
- 规则编辑器：结构化条件 + Rhai 逃生舱，含**字段参考表**、**使用说明**、**可复制的 AI 提示词模板**（详见 §20）与「干跑(dry-run)」预览命中/报错。
- 配置：站点（Key）、下载器（多实例）、存储池、调度间隔。
- 运行日志 / 事件流。
- 前后端 **REST + SSE**（实时推送状态与日志）。

## 14. 技术栈

- 后端：`axum` + `tokio`，`sqlx` + SQLite（**仅存配置 / 加密凭据 / 可选审计事件日志，不存运行态种子台账**），`reqwest`（外部 API），`rhai`（规则脚本），`aes-gcm`（凭据加密），`rust-embed`（打包前端）。
- **持久化范围**：配置与凭据为唯一必存项；审计事件日志（加种/回收记录）可选、可关、仅追加用于溯源与趋势；运行态一律不缓存（§2.1）。
- 前端：JS SPA（建议 **Svelte + Vite**，亦可 React/Vue），构建产物嵌入单一二进制。
- 交付：单一原生二进制 + Docker 镜像。

## 15. 测试策略（CLAUDE.md §8）

纯逻辑单元测试覆盖：规则引擎求值（结构化 + Rhai 上下文）、`ManagedView` 实时拼装与元数据标签解析、空间/配额准入计算、字段映射与折扣/free 判定、HnR 现算判定、回收候选排序与价值评分。外部耦合（站点 API、下载器、SSE）靠编译期检查 + 真实环境手测，产出「待测/已测」报告（CLAUDE.md §7）。

## 16. 部署形态

- 原生：单一二进制 + 数据目录（SQLite + 配置 + secrets），systemd 常驻。
- Docker：镜像内运行，**只需挂载数据卷（SQLite/配置/secrets），无需挂载下载目录**——磁盘空间默认取下载器上报。受权限管控的系统同理。仅在选用「本地 statvfs / 固定配额」来源时才需把对应挂载点暴露给容器。

## 17. MVP 切片与里程碑

1. **M1 站点只读**：`MTeamAdapter::search/profile` + 归一化 + 字段冗余暴露；CLI/日志验证可拉到种子。
2. **M2 规则与配置**：配置存储（**无运行态台账**）+ 结构化规则 + Rhai 逃生舱 + 准入(磁盘/配额) dry-run。
3. **M3 下载闭环**：genDlToken → qBittorrent/Transmission 加种（强制 `autopt` 标签）+ MonitorJob 同步。
4. **M4 滚动回收**：ReclaimJob 全触发器 + HnR 守卫 + 删源文件。
5. **M5 WebUI**：仪表盘 + 在管种子(实时) + 规则编辑器 + 配置 + SSE。

## 18. PT 收益经济学与回收价值评分

养种收益有两条相互**张力**的来源，回收评分需同时建模：

- **上传量（实际流量）**：仅当有 peer 从你这里下载时才产生。偏好「有下载者(leechers>0) 且自己是少数做种者」的种子；free 种子尤其好（下载者零成本→活跃度高、你自己将来的下载也零成本）。新种/热种 leechers 多。
- **魔力值 / 做种积分**：按 NexusPHP 系一般规律，约正比于 `体积 × 做种时长`，并带「做种人数越少加成越高」的稀有做种奖励。**大体积、少人做种、长期持有**的种子积分最高，但这类往往没什么实时上传流量。

二者矛盾：追上传量要热种（人多→你边际上传份额低、积分低）；追魔力要冷门大种（没什么实时上传）。滚动养种就是在二者间权衡：抢新 free 种吃上传爆发，流量枯竭后要么释放、要么（若够大）留着吃魔力。

**价值分（value score）**：对每个在管种子算一个分，既用于挑回收候选（**低分先回收**），也用于替换决策（仅当新候选预期分 > 待淘汰分 + 阈值才替换）。各分量**权重用户可配**，并可被 Rhai `retention_score` 钩子整体覆盖：

```
value = w_up   · 近期上传速率(归一)          // 直接上传收益
      + w_bonus· 魔力速率估算 f(size, 做种时长, 做种人数)  // 魔力收益
      + w_free · 当前 free/2x（布尔→零成本上传）
      - w_sat  · 饱和惩罚(做种人数高且 leechers=0)
      - w_idle · 闲置惩罚(长期零上传时长)
   // 体积对 w_bonus 正向、对空间成本负向，单位空间收益 = value / size_gb
```

- 「近期上传速率」取下载器**瞬时 `upspeed`** 或进程内存中的短时采样（**不持久化**，重启降级为瞬时值），符合 §2.1 无状态原则。
- 排序回收时用**单位空间收益（value / size_gb）**升序，优先淘汰「占地大却不赚」的种子。
- 预设**优化目标**一键设默认权重：`max_upload`（重 `w_up`/`w_free`）、`max_bonus`（重 `w_bonus`、轻饱和惩罚）、`balanced`（**出厂默认**，上传量与魔力并重）。具体公式因 m-team 实际积分规则而异，先按上述原理保守建模并全部暴露为可调参数（见 §21 未决项）。
- **HnR 守卫**是硬约束，不参与打分：未达标者直接排除出回收候选（除非 `allow_break_hnr` 且空间危急，且仍仅告警优先）。

## 19. 回收偏好（rolling-update 用户可配）

1. **回收时机**：
   - `on_pressure`（**默认 / lazy**）：仅当 `projected_free < reserve_threshold` 才回收。最大化总做种体量与魔力。
   - `eager_buffer`：始终保留 ≥ X% 或 Y GB 空闲，提前回收低价值种，给新出现的高价值 free 种留位。
   - `replace_on_better`：即便空间够，若发现价值显著更高的新 free 种、且现有最低价值种 < 新种预期价值 − 阈值，则替换（受最小持有时长 / HnR 守卫约束）。
   —— 即「**分配空间未满时是否就删**」：默认**不删**；选 `eager_buffer`/`replace_on_better` 则会主动腾位。
2. **同优先级淘汰粒度**（需腾出 N 空间、有多个同价值候选时）：
   - `preserve_large`（**默认**）：优先删**多个小种**，保住大种持续的魔力/上传收益。
   - `fewest_deletions`：优先删**一个大种**，少删几个，减少操作、保留更多独立种子条目。
   - `min_overshoot`：背包式选「刚好腾够」的组合，最小化误删体量。
3. **最小持有时长 / 防抖** `min_hold_secs`（≥ HnR 要求）：避免刚下就删；替换需净收益 > 抖动成本阈值。
4. **回收节奏限制**：每轮最多回收 K 个 / 每小时上限，避免误判级联删除。
5. **保护名单**：手动标记「永不回收」的种子——通过给种子打 `autopt:protected` 标签实现（仍寄存于下载器，**无需本地状态**），WebUI 可一键切换。
6. 以上偏好均可被规则 / Rhai 进一步细化（如按分区设不同 `min_hold_secs`）。

## 20. Rhai 帮助面板与 AI 提示词模板

WebUI 规则编辑器内提供，降低用户写 Rhai 的门槛、并方便其用任意 AI 助手代写：

- **字段参考表**：由上下文 schema 自动生成，列出每个可用变量的「名称 / 类型 / 含义 / 示例值」（覆盖 §4 全字段、派生字段、`site_extra`、以及回收场景的 `ManagedView` 字段）。schema 是单一事实源，字段增改自动同步到面板与下方提示词模板。
- **使用说明**：Rhai 语法要点（必须返回 `bool`；可用运算符；单位/时间助手如 `30.gb`、`free_remaining_secs`）、沙箱限制（无文件/网络、求值超时与操作数上限）、可用上下文变量入口。
- **可复制的 AI 提示词模板**：一键复制，用户连同字段参考粘给 AI 助手即可生成合规脚本。模板形如：

  ```
  你是帮我为 PT 养种工具 autopt 编写筛选规则的助手。规则用 Rhai 表达式编写，
  必须返回一个 bool（true=命中）。只能使用下列上下文变量（不得臆造字段）：
  <这里粘贴自动生成的字段参考表>
  约束：
  - 只返回 bool；不要访问文件/网络；保持简单可读，关键处加注释。
  - 数值单位以字段说明为准（大小为字节，另有 size_gb；时间为秒）。
  我的目标：<用自然语言描述，例如「只要 free 且剩余 free>24h、体积<30GB、做种人数<5」>。
  请只输出 Rhai 表达式本身。
  ```

- **干跑预览**：用最近一批种子样本对脚本求值，展示命中结果与语法/运行错误，便于迭代。

## 22. 通知系统（出站，可插拔多渠道）

参考 nonebot2/koishi 的适配器思路，但**仅出站**（不接收指令）。

- **结构化事件**：内部 `broadcast::Sender<Notification>` 总线（与 SSE 日志总线并行）。事件分类细粒度、各带变量字典供模板取值：`adopted` / `torrent_added` / `torrent_deleted` / `scan_result` / `reclaim_preview`(dry-run) / `reclaim_executed` / `error` / `warning` / `summary`(定期)。后续可继续加类型。
- **`Notifier` trait + 适配器**（`crates/notify`）：`telegram`(sendMessage)、`webhook`(POST JSON)、`bark`、`ntfy`、`smtp`(lettre)。每个渠道可多实例，各有 id。
- **`NotificationManager`**：订阅总线 → 按「每事件类型：开关 + 路由到哪些渠道 + 最低 severity + 自定义模板」渲染并分发；带去重/限频。
- **自定义内容**：每事件类型一个 `{占位符}` 模板（默认值 + WebUI 可编辑 + 变量参考）；轻量渲染器。
- **配置与安全**：`NotificationConfig`（渠道列表含加密 token/SMTP 密码 + 事件设置表 + 摘要间隔）。密钥经 AES-GCM 加密落库，绝不入库/外泄。
- **WebUI「通知」页**：渠道开关+凭据、每事件类型开关/路由/模板编辑、每渠道「发送测试」。
- **不做**：Telegram 入站命令（用户暂不需要）。

## 21. 风险与未决项

- m-team API 限频阈值与字段细节需首次真实调用核实（规划期不调）；先按参考实现保守设限。
- **m-team 魔力值/做种积分的确切公式未知且可能随站点调整**：§18 评分按 NexusPHP 系一般原理保守建模，全部暴露为可调权重；接入后可按实测校准，必要时用 `MonitorJob` 观测到的实际魔力增量反推校正。
- HnR 具体规则（最小做种时长/比率）因站而异，需可配置并保守默认。
- Transmission 标签语义与 qBittorrent 不完全等价；`by_path` 护栏可作为不依赖标签的替代。
- Rhai 表达式（含 `retention_score` 钩子）的沙箱资源上限需压测，防用户脚本拖垮调度。
