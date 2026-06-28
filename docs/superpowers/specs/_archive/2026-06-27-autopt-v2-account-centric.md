> **已归档（历史草案）**：本文已被一级规范取代，当前三级架构以 `docs/guidelines/architecture.md` 为准。

# autopt v2 设计规范：以账号为核心的三级架构（重构）

- **日期**：2026-06-27
- **状态**：草案（已与用户逐项确认核心决策；待复核后进入实现计划）
- **取代**：原 `2026-06-26-autopt-design.md` 中「全局 prefs / 全局规则」相关部分；其余基础（无状态、规则引擎、下载器/站点适配、通知、隧道、代理）继续沿用。

## 1. 重构动机

v1 把规则与养种设置都做成**全局**，是设计缺陷。真正的核心资产是**站点账号**（目标是「养账号」——涨上传/魔力/分享率并守住站点规则），下载器只是工具。故重构为**以账号为核心**的三级结构，并内建站点规则安全引擎，做到「万无一失」。

## 2. 站点规则研究（安全引擎的依据）

- **同 IP 多账号 = 作弊/机房行为**：多数私站视为即时封号项；尤其**同一 IP（=同一下载器）下、同一站点的两个账号**风险最高。
- **H&R（NexusPHP/m-team 系）**：下载超阈值后须在 Y 天内做满 X 时长或分享率≥1.0，否则扣 H&R 分、多次失败封号。需**按站点**配 HnR。
- **一账号一 IP**：跨站账号同处一个下载器无妨（站点互不关心彼此 IP）；**同站账号必须分散到不同下载器（IP）**。

→ 安全引擎据此**硬禁止同站多账号绑定同一下载器**（见 §6）。

## 3. 数据模型（简化：下载器 1:1 归属账号）

> **关键简化**（用户确认）：除「全局配置」与「全局站点(类型)配置」外，其余一律组织为「**账号实例 + 其下设的若干下载器**」。下载器**直接嵌套在账号内**（非带 account_id 的全局列表），账号天然 1:1 拥有其下载器，无需多对多绑定矩阵、无需跨账号冲突检测，同站多账号同 IP 天然不可能。

```
GlobalConfig                       // 全局（与做种无关）
   proxy/network、notifications、cf_tunnel(命名隧道+trycf 回退)、master key

site_types: [ SiteType ]           // 全局站点(类型)配置，如 "mteam"
   kind、api_base、默认 scan/reclaim/monitor cron、默认是否走代理、
   站点规则约束(HnR 默认、分区表)

accounts: [ SiteAccount ]          // 账号实例 = 养号核心单元
   id、kind(站点类型)、credentials(api_key 加密)、
   调度：scan cron / reclaim cron / monitor cron（缺省继承站点类型默认）、
   优选下载策略(admission RuleSet)、保种策略(retention RuleSet)、
   HnR(min_seed_secs / target_ratio / allow_break_hnr)、
   评分(objective / eviction / 权重覆盖)、max_add_per_cycle、
   downloaders: [ Downloader ]     // ← 下设的若干下载器（嵌套在账号内）
      id、kind(qbit/tr)、连接(url/user/pass 加密)、
      capacity_cap、save_path、management_scope(隔离标签/路径)、
      weight(账号内多下载器加权分配)、reserve_bytes、buffer_bytes、
      dry_run(模拟运行总开关：合并自 auto_download+自动删除)、
      active_reclaim(主动回收，默认关)、passive_reclaim(被动回收，默认开)、
      paused_on_add
```

字段归属总表：

| 设置 | 层级 |
|------|------|
| proxy / 代理范围、notifications、cf tunnel | 全局 |
| kind、api_base、默认 cron、HnR 默认、分区表 | 全局站点类型 |
| api_key、scan/reclaim/monitor cron、优选规则、保种规则、HnR、objective/eviction/评分、max_add | 账号 |
| 连接、capacity_cap、save_path、隔离标签、weight、reserve/buffer、dry_run(模拟运行)、active_reclaim、passive_reclaim、paused_on_add | 下载器（账号下设） |

### 回收的两种类型 + 模拟运行（2026-06-27 修订）

「自动下载」与「自动删除」合并为单一**模拟运行 `dry_run`** 总开关（默认开、UI 最显眼）：
开=只预览不执行（既不加种也不删种），关=实际加种/删种。避免用户不知设置而无法加种。

回收分两种独立开关（取代原 `reclaim_mode`/`reclaim_timing`）：

- **被动回收 `passive_reclaim`（默认开）**：加种时触发。扫到值得加的新种但空间不足时，
  就地删「单位空间收益更低」的旧种腾位（以旧换新）；**仅当新种单位收益严格高于被删旧种**
  才换（防抖动护栏）。滚动更新的核心，不下新种不触发。
- **主动回收 `active_reclaim`（默认关）**：定时（reclaim cron）触发，与加种无关。剩余空间低于
  `reserve` 即删低效种维持预留（多删到 `reserve+buffer`），始终留好 headroom。

两者都受 `dry_run` 约束（开=仅预览），都按账号 `eviction` 驱逐策略挑 victim、受 HnR 守卫保护。

> objective/eviction/评分**绑定到账号**（每账号不同养种风格）；空间/路径/加种开关**绑定到下载器**（账号下每个 IP 各自管）。

## 3.1 完全脱离本机环境（核心约束）

autopt 不再假设与下载器/种子文件同机，**移除一切本机相关功能**：

- **空间只取下载器上报**：删除本地 `statvfs` 磁盘统计与「本地路径」存储源；可用空间一律来自下载器 `free_space` API，配额由下载器级 `capacity_cap`（纯配置数值）约束。
- **文件操作只经下载器 API**：删除/移除源文件一律用 `Downloader::delete(delete_files=true)`；autopt 自身不触碰本地文件系统。
- **不需挂载下载目录**：Docker/受限主机零文件系统耦合；仅需数据卷存放 SQLite 配置/密钥。
- `management_scope: by_path` 保留——它只匹配下载器**上报的** `save_path`，不访问本地 fs。
- 例外（非种子文件操作、属应用自身基础设施，保留）：数据目录里的 SQLite 配置库与加密主密钥；cloudflared 子进程（仅用于 WebUI 隧道）。

## 4. 编排：以账号为中心（无状态不变）

调度对**每个启用的 SiteAccount** 执行（各 job 由该账号的 cron 触发）：

1. **ScanJob(account)**：按账号 `scan cron` 触发 → 搜其站点(分区/关键词) → 归一化 → 用账号**优选规则**筛 → 准入(空间/配额) → 选下载器(§5) → genDlToken → 加种（打账号专属标签 `autopt:acct:<accountId>` + `tid:<id>`）。
2. **MonitorJob(account)**：按 `monitor cron` 实时读下载器、算 HnR、刷新视图（无状态）。
3. **ReclaimJob(account)**：按 `reclaim cron` 触发**主动回收**（仅对 `active_reclaim` 开的下载器），用账号**保种规则 + HnR 守卫** 评估、维持 `reserve` 预留；是否实删由 `dry_run` 决定。**被动回收**则在 ScanJob 内即时触发（见 §5）。

去重、归属、HnR 仍按 v1 无状态原则：实时查下载器（按账号标签过滤）+ 站点 API。

## 5. 账号内多下载器加种分配（加权）

账号拥有多个下载器时，每个下载器有 `weight`（目标填充率，0–1+）与 `capacity_cap`。
定义某下载器当前**积分值** = `已用(本账号标签内) / capacity_cap`（即填充率）。
加种时在**所有启用**的下载器中，选 `weight − 积分值` 最大者（最欠填、离目标最远），加过去；使各下载器填充率收敛到各自权重。放不下时若该下载器 `passive_reclaim` 开，则触发被动回收以旧换新（§回收两种类型）。是否实际加种由 `dry_run` 决定。

```
candidate 下载器评分 = weight_i − used_i / capacity_cap_i      // 越大越优先
仅在 used_i + 种子大小 ≤ capacity_cap_i 时可选
```

## 6. 安全引擎（万无一失，硬约束）

1. **下载器 1:1 归属账号 = 硬约束**：每个下载器只能归属一个账号（创建/指派时强制；不可被两个账号共用）。**同站多账号同 IP 因此天然不可能**——这是最危险封号情形的根除。
   - **同 IP 软校验 + 醒目提示**：若两个**同 SiteType** 账号的下载器指向相同 host（疑似同一物理 IP），WebUI 醒目标红告警。
   - **添加下载器时**：表单常驻醒目文字提示——「⚠ 切勿让**同一站点的多个账号**使用同一公网 IP 的下载器（含同机不同端口/容器），多账号同 IP 是封号高危行为。请确保此下载器所在主机的出口 IP 与该站点其它账号不同。」
2. **HnR 守卫**（按账号）：未满足 `min_seed_secs`/`target_ratio` 的种子禁止回收；`allow_break_hnr` 仅在下载器级显式开启且空间危急时告警。
3. **容量约束**：每下载器 `capacity_cap` 限制该（账号的）下载器用量；准入校验 `已用 + 候选 ≤ capacity_cap` 且 `≥ reserve`。
4. **删除前实时对账**：只删带本账号标签 `autopt:acct:<id>` 的种子；与下载器实时列表核对，绝不误删手动/他账号种子。
5. **模拟运行默认开**（下载器级 `dry_run`）：默认只预览不执行（不加种不删种），实际运行需用户显式关闭这个最显眼的总开关。

## 7. 调度：cron + 友好预设 UI

- 所有周期（账号的 scan/monitor/reclaim）用 **cron 表达式**驱动（内置 cron 解析与下一次触发计算）。
- WebUI 提供**预设 UI**（免写 cron），底层生成 cron：
  - 「每 N 分钟 / 每 N 小时」、「每天 HH:MM」、「每小时第 M 分」、「自定义 cron」。
  - 类似规则编辑器的结构化 UI；展示「下一次运行」预览。

## 8. 规则导入/导出

- 按**账号**导出其优选+保留 RuleSet 为 JSON（含版本号/字段 schema 版本）。
- 导入到目标账号：可选**覆盖**或**追加**（去重）。
- WebUI：导出→复制到剪贴板/下载文件；导入→粘贴/上传文件→选覆盖或追加→预览→应用。

## 9. cf 隧道（全局，命名优先）

- 配置了**命名隧道**（Cloudflare tunnel token + 域名）→ `/tunnel`/常驻入口用命名隧道，链接为自有域名（不被 SNI 封、稳定）。
- 未配置 → 回退 **trycloudflare** 临时隧道（现有实现）。
- cloudflared 仍内建（env/数据目录/同目录/嵌入/PATH 解析）。

## 10. WebUI 信息架构（重构）

- **全局设置**页：代理、通知、cf 隧道（命名 + trycf 回退）。
- **站点类型**页：每个站点类型的默认（api_base、默认 scan/reclaim/monitor cron、HnR 默认、分区表）。
- **账号**页（核心）：账号列表；每个账号一张卡 / 详情面板：
  - 凭据(api_key)、scan/reclaim/monitor cron（**友好预设 UI**，§7）、优选规则、保种规则、HnR、评分、规则**导入/导出**；
  - **其下设的下载器**（增删改，内联）：**模拟运行 dry_run（最显眼总开关，放最前）**、连接、capacity_cap、save_path、weight、隔离标签、active_reclaim、passive_reclaim、paused_on_add；
  - 软校验：若该账号某下载器 URL 与另一同类型账号的下载器相同 → 醒目告警。
- **仪表盘**：按**账号**展示（上传/魔力/分享率/HnR 风险/下一轮 cron 时间/在管数/账号下各下载器填充率）+ 全局汇总 + 立即运行（按账号）。

## 11. 持久化与迁移

- 仍仅持久化配置 + 加密凭据 + 可选审计（无运行态台账）。
- **不迁移 v1 配置**：用户重头配（清空旧 config）。

## 12. 测试策略

纯逻辑单测：加权分配算法、同IP硬规则校验、cron 下一次触发计算、HnR 判定、规则导入合并/去重、容量校验、账号标签归属。外部耦合真实环境手测。

## 13. 里程碑（重构分期）

1. **M1 数据模型重构**：新 config（三级）+ 校验（同IP硬规则、容量）+ 迁移清空。
2. **M2 编排重构**：以账号为中心的 cron 调度 + 加权分配 + 安全引擎。
3. **M3 HTTP/API 重构**：账号/绑定/站点类型/规则导入导出/cron 预览 端点。
4. **M4 WebUI 重构**：全局/账号/下载器/仪表盘 + cron 预设 UI + 规则导入导出。
5. **M5 命名隧道** + 联调 + 浏览器验证。

## 14. 风险与未决项

- 「一个下载器=一个 IP」是简化假设；若下载器经不同出口 IP，则同IP判定需用户自行确保（文档说明）。
- cron 库选型（如 `croner`/`cron` crate）需支持秒级/标准 5-7 段。
- 加权分配在配额/容量边界的取整与抖动需测。
- m-team 具体 HnR 阈值与分区码需联调核实，先按站点类型默认保守配。
