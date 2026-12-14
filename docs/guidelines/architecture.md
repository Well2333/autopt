# 一级规范：autopt 当前架构（as-is）

> 单一事实源（CLAUDE.md §1）。本文描述 autopt **当前**的整体架构、数据模型、crate 布局、
> HTTP/WebUI、持久化与安全护栏。**选种/评分/准入**细节见
> [`selection-algorithm.md`](./selection-algorithm.md)；**数据分级刷新**细节见
> [`refresh-tiers.md`](./refresh-tiers.md)。冲突时本文与代码为准（合并并取代
> `specs/2026-06-26-autopt-design.md` 与 `specs/2026-06-27-autopt-v2-account-centric.md`）。

## 1. 目标与非目标

`autopt` 是 **Rust + WebUI** 的自托管程序，自动化 PT 站点的「养种 / 滚动更新」以最大化养号收益
（上传量 / 魔力 / 分享率，并守住站点规则）。流程：拉站点种子 → 按规则+评分筛选 → 喂下载器加种 →
监控做种 → 滚动回收（删种 + 删源文件）以腾位换入更优种。首期站点仅 m-team，站点接入做成可扩展抽象。

**非目标（YAGNI）**：不做影视刮削/媒体库；不做辅种（cross-seed）；不做多用户/权限；不安装/管理下载器
本体，仅经其 API 协作。

## 2. 核心约束

### 2.1 无状态 / 单一事实源
autopt 是**近乎无状态**的编排器，不持久化会过时的运行态：
- **事实源唯一**：种子运行态（在管/做种状态、累计上传、分享率、做种时长、保存路径、可用空间）来自
  下载器；站点态（free/折扣、剩余 free、做种/下载人数、体积、发布时间）来自站点 API。实现上允许使用可丢弃
  的内存分级缓存降频，缓存冷或写操作后由事实源重建。
- **元数据寄存于下载器**：用下载器自身的 tag/label 携带管理元数据，从下载器即可重建「我管了哪些种、
  对应站点哪个种」，**无需本地台账**。
- **持久化配置（明文 `config.yaml`）+ 可选观测库 + 上传生命周期小型台账**；速度/列表/站点事实缓存不落盘。`upload-lifecycle.json` 只保留实际上传差分基线和退出时钟（账号/下载器/hash 隔离），否则周期性重启会无限重置硬期限；不作为管理范围或站点事实源。文件缺失/损坏安全重建观察基线。
  凭据以明文存于 `config.yaml`（由数据目录权限保护，不再加密、无 master.key）；审计走内存。
- **可丢弃瞬态**：限频令牌、上行 EMA、单轮工作集只在进程内存（重启重建）。分级刷新缓存（见
  `refresh-tiers.md`）也仅内存，其中站点种子信息缓存按账号做估算容量裁剪，默认每账号 200MiB；
  TODO：后续把该上限改为配置项并暴露到 WebUI。同类还有：**「最近加过/删过」冷却台账**
  （`state.rs::RecentKind`，防
  删加死循环，见 selection-algorithm §5.10）与**连续上行饱和起点 `saturated_since`**（`DlCache`，
  长期饱和只换不进的依据）——均为软保护/软状态，重启丢失只是短暂降级、不产生错误行为。

### 2.2 完全脱离本机环境
autopt **不假设**与下载器/种子文件同机：
- 空间只取下载器上报（`free_space` API）；配额由下载器级 `capacity_cap`（纯配置数值）约束。已**移除**
  本机 `statvfs` / 本地路径存储源。
- 文件操作只经下载器 API（`delete(delete_files=true)`）；autopt 自身不碰本地 fs。
- Docker/受限主机零文件系统耦合，仅需数据卷存 `config.yaml`（及可选观测库/日志）。
- 例外（应用自身基础设施，保留）：数据目录里的 `config.yaml`（明文配置）、可选 `observations.db`、
  文件日志；cloudflared 子进程（仅 WebUI 隧道，二进制外置于数据目录/PATH）。

## 3. 三级架构：全局 → 站点类型 → 账号（下设下载器）

真正的核心资产是**站点账号**（养号单元），下载器只是工具。配置组织为三级，下载器**直接嵌套在账号内**
（1:1 归属，非全局列表 + account_id 绑定）。同一下载器配置项不在账号间共享；若不同账号配置指向同一
下载器 host/IP，则由安全引擎做软校验并在 WebUI 告警（见 §7 安全引擎）。

```
GlobalConfig                       // 全局（与具体养种无关）
   network(代理+范围)、notifications、tunnel(命名隧道+trycf 回退)、
   refresh(数据分级刷新)、tuning(选种预算调参)

site_types: [ SiteTypeConfig ]     // 全局站点类型，如 "mteam"
   kind、api_base、默认 scan/deep_scan/reclaim/monitor cron、deep_scan_pages、
   HnR 默认、use_proxy、include_adult

accounts: [ AccountConfig ]        // 账号实例 = 养号核心单元
   id、kind、api_key(明文)、cron 覆盖、
   upload_rules / bonus_rules（添加期准入，双套）、retention_rules（保留）、
   min_seed_secs / target_ratio / allow_break_hnr（HnR 覆盖）、
   upload_share（上行:魔力 配额滑动条）、recommend_strictness、max_add_per_cycle、
   include_adult、
   downloaders: [ DownloaderConfig ]   // ← 下设下载器（嵌套，1:1）
      id、kind(qbit/tr)、url/user/pass(明文)、capacity_cap、save_path、category、
      management_scope（隔离护栏）、weight（账号内加权分配）、extra_buffer_bytes、
      preference(五档收种偏好)、max_managed_torrents、upload_idle_secs、upload_max_idle_secs、upload_probe_secs、bonus_min_gain_hourly、
      reclaim_strategy(Passive/Active)、paused_on_add、enabled
```

字段归属（代码事实源 `crates/app/src/config/mod.rs`）：

| 设置 | 层级 |
|------|------|
| 代理+范围、通知、cf 隧道、刷新分级、选种调参（`tuning`，含在途预算消化视界 `inflight_horizon_hours`） | 全局 `GlobalConfig` |
| kind、api_base、默认 cron（含深挖 `deep_scan_cron`，默认每 2h、空串=关闭拆分）、`deep_scan_pages`（默认 3）、HnR 默认、use_proxy、include_adult | 站点类型 `SiteTypeConfig` |
| api_key、cron 覆盖（含 `deep_scan_cron`，null=继承站点类型）、upload/bonus/retention 规则、HnR 覆盖、upload_share、strictness、max_add、include_adult 覆盖、付费保护（`allow_paid_download`、`paid_min_ratio`——**软件强制地板 2.0**：生效值一律 `max(配置,2.0)`（`paid_protection::PAID_MIN_RATIO_FLOOR`），旧「0=不设下限」废除，钳制只在使用处做、绝不改写用户存档值；上传冗余门 `paid_min_surplus_gb`：U−D 须严格大于该值才许付费下载，默认 100 GiB、0=不启用——分享率是账号的事，故整组在账号级） | 账号 `AccountConfig` |
| 连接、capacity_cap、save_path、category、隔离护栏、weight、extra_buffer、reclaim_strategy、paused_on_add | 下载器 `DownloaderConfig` |

> 配额/评分/规则**绑定账号**（每账号一种养种风格）；空间/路径/容量**绑定下载器**（账号下每个 IP 各自管）。

### 3.1 收种偏好（下载器级）

`preference` 唯一控制新种硬过滤、路由权重及队列目标，五档为 `upload_only / prefer_upload / balanced /
prefer_bonus / bonus_only`。仅类拒收另一类新种；仅上行还清理明确魔力目的的旧种和连续无上传的冷种。偏好类软加权，均衡按账号配额。强度 `仅 > 偏好 > 均衡`。
旧 `accepts` 在下载器反序列化时合并，强度相等保留 `preference`；新序列化不输出旧字段。
`load_config` 只在发现旧字段时验证并原子落盘迁移，保留未知字段及凭据，备份原文件，后续读取幂等。
兼容 YAML 与旧 API 输入；不可识别的偏好报错，不静默降级。

### 3.2 模拟运行与回收策略
- **模拟运行（dry_run）**：scan/reclaim 入口的运行参数，开=只预览（既不加种也不删种）、关=实际执行。
  WebUI 测试用，dry_run 下不发任何通知。
- **回收策略 `reclaim_strategy`（下载器级，二选一，回收始终启用其一）**：
  - `Passive`（默认）：**被动回收**——加种空间或持仓槽位不足时「以旧换新」，删单位空间收益更低的旧种腾位
    （滚动更新核心）；数量超限和仅上行生命周期清理独立执行。
  - `Active`（含被动）：额外按 `reclaim_cron` 定时触发，把托管总量压回 `capacity_cap` 以内维持预留。

## 4. 数据模型（`crates/core/src/model.rs`，全项目唯一事实源）

- **`TorrentView`**：喂规则引擎的扁平「站点态」视图，站点字段全量映射 + 派生字段（`size_gb`/`age_secs`/
  `free_remaining_secs`/`seeder_leecher_ratio`…），未建模字段进 `site_extra`（冗余暴露，供 Rhai）。
  `Discount` 枚举含 `Normal/Percent50/Percent70/Free/Free2x/Other`，提供 `is_free()` 与
  `upload_multiplier()`。`official` 标识官方种（魔力独立加成、不受 50 做种上限）。
- **`ManagedView`**：「运行态」在管种子视图，**每轮实时拼装、不持久化**（`orchestrator/assemble.rs`）。
  由下载器列表 + tracker 归属索引 + 标签解析（site/protected/dlrate_* 等）+ comment/tid 解析 + 现算字段
  （`hnr_satisfied`、`upload_per_gb`）组成；站点态字段（seeders/leechers/official/discount）拼装时留空，
  需要时由站点 API 现查或分级缓存补全。
- **`UserStats`**：账号在站点的统计（上传/下载/分享率/魔力），仪表盘用。
- **标签命名（`model::tags`）**：`autopt`（总隔离标签 ROOT）、`autopt:<site>`、`autopt:acct:<accountId>`
  （账号专属归属标签）、`autopt:protected`（保护免回收）、`dlrate_*`（当前折扣/免费到期档）、
  `autopt:throttled`/`autopt:dlforce`/`autopt:forced`/`autopt:partial` 等运行标签。站点种子 ID 优先从
  种子 comment 派生，老数据可回退 `tid:<id>` 标签；`free_until:<ts>` 保留为旧标签解析兼容。

## 5. crate 布局

| crate | 职责 |
|------|------|
| `core` | 纯逻辑：数据模型、规则引擎(`rules/`)、空间/配额准入(`admission.rs`)、价值评分(`scoring.rs`)、组合反馈式动态准入(`relative_admission.rs`)、选种调参(`tuning.rs`)、管理隔离护栏(`scope.rs`)。无外部 I/O，最大化可单测。 |
| `site` | `SiteAdapter` trait + `MTeamAdapter`(`mteam.rs`) + 令牌桶限频(`ratelimit.rs`)。把站点响应归一化为 `TorrentView`。详见 [`site-adapter.md`](./site-adapter.md)。 |
| `downloader` | `Downloader` trait + `qbittorrent.rs`(唯一受支持后端)。统一 add/list/status/delete/free_space/speed_info/list_downloading/set_*_limit/add_tags/remove_tags/files/set_file_priorities。trait 及其 default no-op 保留为「可选能力优雅降级契约」(§9)便于未来接入新后端;Transmission 因 RPC 无 per-file 可用性/force-start/share-limits(文件优化/队列绕过/魔力保活无法实现)已移除。 |
| `notify` | `Notifier` trait + 多渠道适配器(`adapters.rs`：telegram/webhook/bark/ntfy/smtp) + 事件(`event.rs`) + 模板渲染(`template.rs`)。仅出站。 |
| `app` | 编排(`orchestrator/`)、HTTP+WebUI(`http.rs`/`embed.rs`)、配置(`config/`)、分级刷新缓存(`cache.rs`)、推荐向导(`recommend.rs`)、观测记录(`observe.rs`)、通知管理(`notify_manager.rs`)、cron(`cronutil.rs`)、状态(`state.rs`)。 |

## 6. 编排（以账号为中心，`crates/app/src/orchestrator/`）

单 ticker 每 5s 检查各启用账号的 scan/deep_scan/reclaim/monitor cron 是否到点（`tick`），到点触发对应 job：

1. **ScanJob (`scan_account`)**：搜站点（normal 区，账号开启则加 adult 区）→ 双套规则粗筛并分类（刷上行/
   刷魔力）→ 组合反馈式动态准入（相对持仓择优）→ 评分精排 → 按 `upload_share` 配额取候选 → 加权选下载器
   （`alloc.rs`）+ 上行饱和/50 槽门控 → 必要时被动以旧换新腾位 → genDlToken 加种（打
   `autopt`/`autopt:<site>`/`autopt:acct:<id>`/`dlrate_*` 标签；站点 tid 写入种子 comment）。去重优先靠
   comment 派生的站点 tid，老种回退 `tid:<id>` 标签。**扫描分两档
   cron**：浅扫（`scan_cron`，高频接新种）与深挖（`deep_scan_cron`，低频翻页挖冷门/大免费种；cron 无效
   或空串则不排班、回退全量），两档走同一 job 函数体、仅搜索面不同。算法细节见
   [`selection-algorithm.md`](./selection-algorithm.md)（扫描两档见其 §5.8）。
2. **MonitorJob (`monitor_account`)**：处理折扣档、付费下载保护、免费到期/限免临期停载、死种清理、
   队列感知择优、文件优化与魔力保活。读取下载/做种/总活动三种上限，队列开启时停止强制绕过，
   用 `autopt:queue-held` 暂存低优先级种、维持有限候选池，活动上限由原生队列仲裁；保护/手工强制/校验任务固定预留，普通非托管任务不当作永久预留；未开启时保留原行为。
   队列写入按下载器 URL 串行化，失败不启动替补。有限期 free 主要由 `dlrate_free_<ts>` / `dlrate_2xfree_<ts>` 标签驱动，
   旧 `free_until:<ts>` 仅作兼容。
3. **ReclaimJob (`reclaim_account`)**：仅对 `reclaim_strategy=Active` 的下载器执行定时主动回收，按双维度
   实时价值双排行选删（见 selection-algorithm）。被动回收在 ScanJob 内即时触发。

**账号内多下载器加权分配**：各下载器有 `weight`（目标填充率）与 `capacity_cap`。加种时在「不删旧种即可
放下」者中选 `weight − 填充率` 最大者（最欠填）；放不下再走被动回收/突发缓存（`plan_placement`）。

**下载器故障域**：单个下载器快照失败时只把该实例从本轮放置集合隔离，绝不把未知用量当 0；同账号其余取得
完整快照的健康下载器必须继续扫描，避免一个离线大盘拖停全部滚动策略。qBittorrent 返回 403（常见于实例重启后
SID 失效）时，客户端串行重新登录并重试原请求一次，避免必须重启 autopt 才能恢复。

下载器 Web API 可达不代表 tracker 可达。编排从下载器 API 有界抽查本站 tracker 的明确 DNS/网络错误，按账号/下载器隔离，复用 T3 缓存；故障实例停止新增和低收益回收，清除仅上行旧观察时钟，连通恢复后重新观察。其他实例继续工作。仪表盘显示故障类型，不记录原始 tracker URL/passkey；具体规则见选种算法 §6。

数据分级刷新由 `cache.rs` 后台轮询维护，仅一行指针：详见 [`refresh-tiers.md`](./refresh-tiers.md)。

### 6.1 定时任务一律 crontab 驱动（硬约束）

**本项目内所有「定时/周期执行」的任务都必须由 cron 表达式驱动、可配置**（6 段含秒，`cronutil.rs` +
`cron` crate 已具备秒级粒度，故连秒级高频任务也能用 cron 表达，无「cron 粒度不够」的借口）。禁止再用写死
的 `tokio::time::sleep(固定秒)` 或写死间隔常量来实现周期任务。

- **已合规**：`scan` / `deep_scan` / `monitor` / `reclaim` —— 单 ticker 每 5s 检查各账号 cron 是否到点。
- **已合规**：定期摘要 `notify summary`、账号 profile 刷新、观测采样、更新检测均已改为 cron 配置驱动。
- **分级刷新 T1/T2/T3（`cache.rs`）**：本质是高频数据轮询，可保留「间隔秒」表达，但间隔须**可配**且概念上
  等价于 cron 的 `*/N * * * * *`；若统一到 cron 调度器亦可。新增此类任务须显式说明为何不用 cron。

**新增任何周期任务时**：默认接入统一 cron 调度（提供 `*_cron` 配置字段 + 默认 cron + WebUI 预设），
`cronutil::next_after` 计算下次触发；不得新增写死间隔的后台循环。违反此约定视为架构缺陷。

## 7. 安全护栏 / 安全引擎（硬约束）

1. **下载器配置 1:1 归属账号**：每个下载器配置项只能属于一个账号（嵌套结构天然保证）。若同 SiteType
   不同账号配置了相同 host/IP，`config::same_ip_warnings` 会软校验并在 WebUI 醒目告警；添加下载器表单
   常驻「切勿让同站多账号共用同一公网 IP」提示。
2. **管理隔离护栏 `management_scope`（下载器级，`core/scope.rs`）**：决定 list/delete/reclaim 作用于哪些
   种子，防误删用户手动种子。
   - `by_tag`（默认）：只管带 `autopt` 标签的种子；注入时强制打标签，最安全。
   - `by_path`：只管 `save_path` 前缀匹配的种子（只匹配下载器**上报的**路径，不访问本地 fs）。
   - `by_tag_and_path`：同时要求 `autopt` 标签与 `save_path` 前缀匹配，取交集。
   - `off`：管全部种子（危险，仅专用下载器）。
   **删除前再与下载器实时列表对账核验归属**，双保险。`assemble` 在 `by_tag` / `by_tag_and_path` 下绝不把未打
   标签的种子纳入在管视图，故它们不会被删/计空间。
3. **非托管同站种子绝不触碰**：`nonmanaged_same_site` 统计「同 tracker 但无 autopt 标签」的用户自有种子；
   其体积不计入 autopt 容量、绝不被删，但计入魔力与 50 做种上限（保守按非官方计名额）。
4. **接管已有种子（仅 `by_tag`）**：默认只管自己加的种；提供手动一键接管（`manual_adopt`），
   但只接管当前账号站点 tracker 命中的未打标签种子；接管后即便一个下载器混挂多站，所有在管拼装/统计/回收
   仍要通过内存 tracker 索引确认属于本站，操作前显式警告。
5. **HnR 守卫**：未满足 `min_seed_secs`/`target_ratio` 的种子默认禁止回收；`allow_break_hnr`（账号级）仅
   在空间危急时突破（仍优先告警）。站点无 H&R 要求时阈值取 0 ⇒ 始终满足（如 m-team 默认无 H&R）。
6. **凭据存储（明文 + 不外泄）**：下载器密码、API Key、隧道 token、SMTP 密码等以**明文**存于
   `data/config.yaml`（不再加密、无 `master.key`/`AUTOPT_SECRET`；由数据目录文件权限保护）。但**绝不出 WebUI**：
   `/api/config` 仅回 `has_*` 布尔（`http.rs::redact`），写入留空则按 id 回填旧值（`process_secrets`）。
   m-team API Key 绝不外泄、绝不过量调用。日志默认脱敏（如 Telegram token 不随错误进日志）。
7. **WebUI 访问令牌**：所有 `/api/*`（除 `/api/health`）需携带 `global.api_token`
   （`Authorization: Bearer` 或 SSE 的 `?token=`，常量时间比较）。令牌空则启动自动生成并写回 `config.yaml`、
   打印到日志；同样只回 `has_api_token`。默认监听 `127.0.0.1`（容器用 `AUTOPT_ADDR=0.0.0.0` 覆盖），不启用 CORS。

## 8. HTTP / WebUI（`crates/app/src/http.rs` + 嵌入式 SPA）

- 前后端 **REST + SSE**（实时推送状态与日志）。前端 SPA（Svelte）构建产物经 `rust-embed` 嵌入单一二进制
  （`embed.rs`）。
- 信息架构：全局设置页（代理/通知/cf 隧道）、站点类型页（默认 cron/HnR/分区）、账号页（核心：凭据、cron
  友好预设、双规则编辑器 + Rhai 逃生舱、保留规则、HnR、配额滑动条、严格度、规则导入/导出、推荐向导、下设
  下载器内联增删改含最显眼的 dry_run 开关）、仪表盘（按账号展示上传/魔力/分享率/HnR 风险/下一轮 cron/在管
  数/各下载器填充率 + 全局汇总 + 立即运行）。
- 每个 HTTP 请求新建 `Orchestrator` 但共享同一 `AppState`（运行态客户端、缓存、调度表、日志/通知总线）。

## 9. 持久化概览

落盘项（均在数据目录 `AUTOPT_DATA_DIR`，默认 `data/`）：
- **`config.yaml`**（明文 YAML，`config/mod.rs`）：整份 `Config`（含明文凭据 + `api_token`），经 `/api/config`
  读写、原子写（temp+rename，旧文件备份为 `config.yaml.bak`）。**选种调参 `tuning` 与刷新 `refresh` 都在此文件内，
  改即生效、无需重编译**。
- **`observations.db`**（SQLite，`obs.rs`，**默认关、关时不建库**）：`obs_torrent` 记录按下载器和加种批次区分的实际传输，`obs_transfer_account` 复用站点统计快照。上行预算合并近三天记录和现存任务，按批次去重。**纯本地，绝不外发**（云端遥测已拆除，见 §10；账号级魔力快照已验证后移除）。
- **文件日志**（`data/logs/`，logroller：本地时区日切 + xz 压缩 + 留存 N 份）。
- 审计事件（add/delete 等）仅存**内存**，供仪表盘计数/溯源，不落盘。

> 平台化演进（config 外置为 `config.yaml`、观测拆独立库、文件日志、自更新/分发）见
> `specs/2026-06-29-platform-storage-logging-distribution.md`（活跃平台规范）。

## 10. 已移除/废弃

- **本机存储源**（statvfs / 本地路径）：已删，空间只取下载器上报（§2.2）。
- **云端遥测 / 上云调参**：2026-06-28 已整体拆除（上报通道、征询弹窗、`TelemetryConfig` 等）。**只保留本地
  观测记录**。未来优化方向 = 按下载器本地自适应，不上云。

## 11. 技术栈

`axum` + `tokio`（HTTP/异步）、`serde_yml`（`config.yaml`）、`sqlx` + SQLite（仅可选观测库）、`reqwest`
（外部 API）、`rhai`（规则脚本沙箱）、`rust-embed`（嵌入前端）、logroller（文件日志）、cron 解析（`cronutil`）、
`self_replace`（自更新原地替换）、cloudflared（WebUI 隧道，外置）。前端 Svelte SPA。交付：单一原生二进制 +
Docker 镜像（只需挂数据卷）。

## 12. 测试策略（CLAUDE.md §8）

纯逻辑单测集中在 `core`（评分/动态准入/空间准入/规则求值/隔离护栏/折扣解析）与 `app/orchestrator`
（加权分配、回收放置规划、free 窗口可行性、ManagedView 拼装、配额拆分、cron、同 IP 校验、EMA 平滑）。
外部耦合（站点 API、下载器、SSE）靠编译期检查 + 真实环境手测（CLAUDE.md §7）。

### 持仓资源约束（2026-10）

下载器 `max_managed_torrents`（null=根据有限活动队列/连接设置推导；0=明确不限）、`upload_idle_secs`（默认 21600 秒，夹 300..604800）、`upload_max_idle_secs`（默认 172800 秒，夹 900..2592000 且不小于轮换周期）、`upload_probe_secs`（默认 900 秒，夹 300..86400）、`bonus_min_gain_hourly`（默认 0.02 B/h，夹 0..10）。纯逻辑在 `core::holdings`，观察台账以 0600 原子持久化，按账号/下载器/hash 隔离；切出仅上行清空对应记录，恢复偏好重新观察，跨进程重启继续计时。所有使用处钳制，不改写旧显式用户值。

仅上行监控复用已有全量快照，明确魔力标签且无上行目的/当前上传的种在保护/H&R 允许后每轮最多清理 15 个，包含明确取消的魔力在途；正上传魔力种改标为上传目的。上行生命周期使用实际累计上传差分，无完成进度或完成后 6h 的前置条件。软退出累计可服务时间，按空间/槽位/库存/上行利用率动态调整，并给实际贡献额度；无有效贡献硬期限包含自动暂存/原生排队的墙钟时间。手停/保护/H&R/校验/错误/搬移仍保护；失联不补服务时间，删除必须有当轮新鲜样本。台账写失败停止该批生命周期删除。切换偏好无需等待容量不足或新候选。删除后失效全量与空间缓存、记录审计/通知及删除冷却。

持仓数量独立于活跃队列及 Active/Passive 回收模式；reclaim 包含相同的仅上行生命周期预览及资源清理。全账号完整公式（含只读非托管）计算数量槽位的魔力机会损失，每次删除后更新，分批向上限收敛。活动上限继续交给原生队列，非托管种不进入删除集合。候选加入/成功删除同步投影本轮持仓、数量和收益，失败删除不得释放数量槽位或改变后续收益基线。

完成宽限及新囤保护使用 `completed_age_secs`（下载器 `completion_on` 派生的墙钟年龄），未知时才回退 `seeding_secs`。排队暂停不再延长“刚完成”免死期；H&R 满足判定仍用真实累计做种时长，不被完成年龄替代。

### 加种落地确认（2026-10-31）

站点适配器取得临时签名链接后，在 autopt 进程取回并校验种子元数据，向下载器传 Bytes；下载客户端与站点 API 使用相同代理规则，但不向签名链接附 API key。core::metainfo 提供有界 bencode 扫描与原始 info 字节散列；下载器通过 AddOpts.expected_hashes 接收确认标识，无需依赖 core。qBit 加种后做定向 hash/标签确认，未实际载入时不计成功；避免异步 URL DNS 失败产生幽灵持仓和已加冷却。原生队列仍生效，4/5 兼容 paused/stopped，非托管种不凭重复 hash 接管。
