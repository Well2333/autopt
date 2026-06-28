> **已归档（历史草案）**：选种算法部分已被一级规范 `docs/guidelines/selection-algorithm.md` 取代。
> 文中「云端遥测/上云调参」已拆除、仅作历史留存（本地观测保留，见 architecture.md §9）。

# 选种算法优化 + 一次性遥测数据 schema（实机重研版）

> 日期：2026-06-28（基于实机 m-team API 返回 + 下载器字段重新研究后**完全重写**）
> 分支：feat/mvp
> 取代此前的「自适应模板/ROI 闭环」草案。核心结论：
> ① 现在用启发式（rhai/规则 + 评分）做选种，**先优化、先跑**；
> ② 同时在本地**一次性、周全地**采集数据（发布后几乎无法再改字段），积累一段时间；
> ③ 之后离线大数据分析 → 产出「云端参数」下发给 opt-in 用户（见
> `[[posthog-telemetry-keys]]`、`[[telemetry-dev-tooling-and-schema]]`）。
> **取数工具只属开发者，绝不进软件。**

---

## 0. 实机研究：m-team 单种实际返回字段（2026-06-28 实测）

`POST /api/torrent/search` 每个种子（顶层 + `status` 子对象）实际含：

**顶层**：`id, createdDate, lastModifiedDate, name, smallDescr, imdb, imdbRating, douban,
doubanRating, dmmCode, author, category(数字码), source, medium, standard, videoCodec,
audioCodec, team, processing, countries[], numfiles, size, labels, labelsNew[], msUp,
anonymous, infoHash(下载后才有), hasChineseSubtitle, collection, inRss, canVote, imageList[]`。

**status**：`pickType(normal/official…), toppingLevel, toppingEndTime, discount(FREE/…),
discountEndTime, timesCompleted(累计完成数), comments, views, hits, support, oppose,
status, seeders, leechers, banned, visible, promotionRule, mallSingleFree,
lastAction, lastSeederAction`。

**关键新信号（此前没用到）**：
- `timesCompleted`：累计下载完成数 = **已被证明的需求/热度**（比瞬时 leechers 更稳）。
- `msUp`：**单种上传/做种加成倍率**（直接影响魔力产出；实测值 "10"，**量纲未确证** → 先采集别硬编）。
- `views/hits/comments/support/oppose`：站内关注度（潜在需求先行指标）。
- `toppingLevel/toppingEndTime`：置顶（曝光高→更多 leechers）。
- `imdbRating/doubanRating`：外部口碑（热度代理）。
- `lastAction/lastSeederAction`：活跃度新鲜度。
- `numfiles/source/medium/standard/videoCodec/audioCodec/team/category/countries/hasChineseSubtitle`：
  内容类型与制作属性（不同类型的上传/魔力表现可能差异大）。

下载器侧每种可得：`uploaded(累计上传), ratio, upspeed(当前), seeding_time, progress, state, size`。
环境/账号侧：上/下行限速、可用空间、capacity_cap、并发下载数、托管数、同站非托管数、50 槽占用、
当前策略(objective/upload_share/strictness)、该种**准入归类**(刷上行/刷魔力)。

---

## 0.5 实机反推的 m-team 魔力公式（官方 wiki 确证，6 范例复算命中）

`B = 50·(2/π)·arctan(A/L)·(1+P/100)`（魔力/小时），常数 `L=300, T0=4周, N0=7`：
- 基础池 `A = Σ_{前50} f_time(T)·S·f_rare(N)`，`f_time=1−10^(−T/T0)`、`f_rare=1+√2·10^(−(N−1)/(N0−1))`。
- 官方独立池（无 50 限、超线性）`P = √(Σ_{官方} f_time·f_rare·S^1.5)`（%）。

**用于排序/准入的关键**：arctan 与 √ 都是**全局共同因子，在「谁更值得」排序里约掉** →
**准入只用内层键** `a=S·rarity`（魔力）、`q=S^1.5·rarity`（官方）。时间因子 f_time 对长期做种≈1，
精确化（给候选/在管按 age 算 f_time、去掉旧 `OFFICIAL_K=0.5`/`BONUS_NORM=120` 魔法常数）留 P2。
来源：m-team 官方 wiki《官方種子魔力獎勵公式》。

## 1. 启发式算法优化（rhai/规则 + 评分 + 组合反馈式动态准入）

原则：准入模板做「粗筛（绝对硬约束）」、**组合反馈式动态准入做「相对持仓择优」**、评分做「精排」、
回收与添加独立、运行态门控（带宽/空间/饱和/50 槽）实时。

### 1.0 组合反馈式动态准入（**已实现** `crates/core/src/relative_admission.rs` + orchestrator 接线）
候选不再用固定阈值，而是**相对当前持仓**判定（用户要求）：
- 刷魔力：候选 `a=S·rarity` 须挤进在管基础池前 `bonus_rank_target`（满槽看门槛×(1+margin)；未满槽放行；
  官方种走独立池直接放行；非托管做种数占池底名额）。
- 刷上行：候选**预测口径** `predicted_upload_value`（leechers/seeders/折扣，与在管同口径、冷启动友好）
  须超过持仓预测价值的 `q` 分位 ×(1+margin)。
- strictness 调：名次目标 50→35、上行分位 0→0.30、裕度 2%→20%；持仓样本<5 旁路（冷启动）。
- 9 个纯函数单测覆盖边界（满/未满/官方/非托管/分位/冷启动/抖动死区）。

### 1.1 准入模板（`recommend.rs`，**只留绝对硬约束**；相对好坏交 §1.0 动态准入）
- **刷上行**：
  - 规则 A「当前有人下」：`is_free && free_remaining>Hh && leechers>=1 && size<=up_size`
    + rhai 竞争比 `leechers*K >= seeders`（K 20→3，整数乘法规避 int×float）。
  - 规则 B「已证明热门」：`is_free && free_remaining>Hh && completed>=C && size<=up_size`（C 30→600）。
- **刷魔力**：`is_free && free_remaining>Hh && size<=bn_size`（**删掉固定 size≥bn_min / seeders≤S**——
  大+冷门自然 `a=S·rarity` 高，由动态准入挤前 50 体现）。
- 删掉的固定相对阈值：`leechers>=L` 缩放、`size>=bn_min`、`seeders<=S`（已由 §1.0 取代）。
- 每轮加种数 = **下行带宽**决定（已实现），再受可用空间头寸夹一层。

### 1.2 评分（`scoring.rs`，精排）
- 刷上行价值：`leechers`（当前需求）× `swarm_competition=1/(1+seeders/10)`（做种竞争）× 折扣倍数。已实现。
- 魔力价值：维持 `size×rarity(seeders)+官方 S^1.5`；**msUp 暂只采集**（量纲未定，待数据定标后再纳入）。
- 回收：上行维度用实测 `up_rate/upspeed`，魔力维度用估算；双排行取低移除。已实现，不变。
- `timesCompleted` 的对数热度项进评分，**随 P2 给 ManagedView 扩字段时一并加入**（避免现在为单字段
  改动全部构造点）。准入阶段已用 `completed`（见 §1.1 规则 B），核心收益已落地。

> msUp/外部评分/置顶等「不确定如何加权」的信号：**现在一律只进数据采集**，靠后续分析定权重，
> 避免拍脑袋硬编。

---

## 2. 一次性遥测数据 schema（周全设计；发布后基本不可改）

事件 `obs_torrent`（每条种子一个 event，即时上报、失败顺延；详见 §3）。属性分五组，**全部采集**：

### 2.1 标识/分组（匿名）
`ts`(采样 unix)、`acct_h`/`tid_h`(加盐哈希)、`region`(eu/us)、`app_ver`。

### 2.2 种子静态属性（站点侧）
`size_bytes`、`numfiles`、`category`、`source`、`medium`、`standard`、`video_codec`、`audio_codec`、
`team`、`countries`(数组→拼字符串)、`has_chinese_subtitle`、`age_secs`(now-createdDate)、
`imdb_present`/`imdb_rating`、`douban_present`/`douban_rating`、`official`(pickType)、`topping_level`。

### 2.3 促销/折扣（成本与魔力）
`discount`(FREE/2XFREE/…)、`free_remaining_secs`、`ms_up`(原始值)、`mall_single_free`、`promotion_rule`。

### 2.4 群体/需求（核心）
`seeders`、`leechers`、`times_completed`、`views`、`hits`、`comments`、`support`、`oppose`、
`last_action_age`、`last_seeder_action_age`。

### 2.5 实测产出（下载器侧，随时间）
`uploaded`(累计)、`up_rate_bps`(uploaded/seeding_secs)、`upspeed`(当前)、`ratio`、`progress`、
`seeding_secs`、`held_secs`(我方持有时长)。

### 2.6 环境/策略上下文（用于归一与「策略有效性」分析）
`dl_limit_bps`、`up_limit_bps`、`free_space_bytes`、`capacity_cap_bytes`、`used_bytes`、
`concurrency`(在下载数)、`managed_count`、`nonmanaged_same_site`、`seed_cap`(50)、
`up_ema_bps`(平滑上行)、`sat_pct`(饱和阈值)、`objective`、`upload_share`、`strictness`、
`admitted_as`(upload/bonus/none)。

**为何如此全**：上传/魔力的真实产出受「带宽、空间、并发、50 槽、当时策略」强烈调制；只有把这些上下文
一并记下，离线分析才能把「种子特征→产出」与「我方环境→产出」解耦，学到可迁移的参数。缺任一组都可能
让历史数据无法用于某类分析，而**后期补不回来**。

### 2.7 账号级快照 `obs_account`（魔力反推）
`ts, acct_h, uploaded, downloaded, bonus, bonus_per_hour(增量/Δt), managed, seed_slots_used,
nonmanaged, region, app_ver`。魔力是账号级、不按种归属 → 靠**增量 + 当时在做种集合**离线归因。

### 2.8 本地存储
本地 SQLite（已有 `obs_torrent`/`obs_account`）扩列承载以上全部字段；本地长期留存（即便不 opt-in
也本地记，供本机自适应的未来可能）。上报只在 opt-in 时进行。

---

## 3. 上报与云端参数（⚠️ 已弃用并拆除，2026-06-28，commit 6d9a769）

> 重新评估：魔力是已反推的**精确公式**（无需学习）、上行是**粗粒度且因机器环境而异**（本地特性、
> 不可跨用户众包）→ 云端调参 ROI 低。**已删除全部上云遥测**（上报通道 `telemetry.rs`、征询弹窗、
> 可达性自检、`TelemetryConfig`、相关路由/类型）。**只保留本地观测记录**（`observe.rs`→`obs_torrent`/
> `obs_account`）。未来优化 = 按下载器本地自适应（见 §3.5 + 待实现 `core/profile.rs`），不上云。
> 下面原"上云"内容仅作历史留存。

### （历史·已弃）原上报与云端参数设计
- **即时上报**：观测采样写完本轮即发 `/batch/`（每条 1 event），失败则水位不前、整批顺延（抗抖动）。已实现。
- **拉参资格** = 最近 3 天内有有效上报（person 属性 `last_upload` + 服务端 flag 门槛），非开关。已实现。
- **同意弹窗**：未决定用户初次访问征询。已实现。
- **云端参数应用**（待数据足量后）：离线分析产出参数组（评分权重、swarm_k、各信号系数、msUp 定标、
  分类型策略…）→ PostHog flag/remote-config 下发 → opt-in 且有资格者拉取应用；其余用内置固定权重。
- **取数**：开发者本地用 Personal API Key 拉 US/EU 两项目合并分析（**工具不进软件**）。

---

## 3.5 实时/动态再平衡设计（两轮多智能体迭代收敛 + 红队核码硬化）

> 由 2 个 Workflow（5方案生成→评审→综合；3视角红队核码→精炼）收敛而来。骨架=连续组合再平衡(28/30)。

**架构：两层节拍**（诚实区分实时维度/周期维度）：
- scan_cron（唯一 m-team 搜索口）末尾跑 swarm 维度增量再平衡（唯一能拿新鲜 seeders/leechers 的时机）。
- 下载器 T1 节拍(2~10s,零API)只跑实测维度护栏（upload_value/progress）；**T1 永不真删**，只产建议交持锁执行。
- free_until 本地定时器（零API事件源）：`min(free_until)−GRACE` 设单 tokio 定时器触发 monitor。

**统一边际口径（按池分离，红队修正两条 fatal）**：
- 上行池：换入/换出**共用需求侧** `mvd_up=predicted_upload_value/size_gb`；实测 `upload_value≥HIGH_UPLOAD_POTENTIAL`
  仅作「保护在传热种」旁路否决，不与预测值同台比；相对死区(超 5%)防抖，不用绝对 EPS。
- 基础魔力池：换手净增益用**精确边际魔力** `50·(2/π)·[arctan((A−old+cand)/L)−arctan(A/L)]`(L=300)，
  与 swap_cost 同为「魔力当量」（修掉 ΔA 量纲错 + arctan 凸性忽略）。付费种禁止被魔力换手 swap-in。
- 官方池独立、受保护、不参与被换出。swarm_stale(get_site=None→seeders=0→rarity 虚高)排除出 worst_held。
- held 侧 free/discount 恒 0（reclaim 富化不补），**仅候选端**用 free（H_up）。

**H_up 产出窗口折扣**：`t_dl=size/(dl_limit·0.7/(comp+1))`（复用 free_window_fits 同口径）、`H_up=free_remaining−t_dl`、
`window_factor=clamp(H_up/3600,0,1)`，H_up≤0→0（下完即到期→上行价值归零）。补现有"剩30分vs剩6天free近乎同分"真空。

**account 调度锁**：落 **AppState**（HTTP 每请求新建 Orchestrator 共享同一 AppState，锁放实例=无效），
scan/reclaim/monitor/rebalance/free定时器 五处统一 acquire；杜绝并发删同 info_hash。

**新增**：`crates/core/src/rebalance.rs`(纯逻辑)；CandidatePool(cache.rs,冻结完整 TorrentView 派生量,读池时重算 free)；
P4 单臂岭回归影子(默认β=0)需新增 `admit_feat` 表冻结收种特征(obs_torrent 无 x)；`get_kv/set_kv` 已存在可复用。

**分阶段(每步 TDD 可独立合入)**：
- **P0** free_until 本地定时器：纯函数 `next_free_deadline(free_untils,now,grace)`；零字段改动/零API。
- **P1** H_up 窗口折扣：纯函数 `window_factor`/`effective_t_dl`；零字段改动/零API。
- **P2** CandidatePool + swarm 维度再平衡（先 dry_run）。**P3** 实测维度秒级再平衡（先落 AppState 锁）。
- **P4** 上行单臂影子学习（默认关、需 admit_feat 表）。
- 被证伪删除：idle 降权(idle_secs≡0)、predicted vs 实测同台比、ΔA 跨量纲、"复用 obs_torrent 做 P4 reward"。

## 4. 不变量 / 安全
- m-team API Key 不外泄、不过量调用；非托管同站种子绝不动。
- 遥测默认关、未 opt-in 绝不外发；上报剔除一切隐私（站点用户名/IP/凭据/种子名/原始 tid→哈希）。
- 写入 key 走环境变量、取数 Personal Key 仅开发者本地（gitignored）；源码零 key。
- 回收仍受保护标签 + H&R 约束。

## 5. 阶段
- **P1（本次）**：实机研究 ✓；优化 rhai/规则模板（proven-demand `completed` 第二条规则 + 魔力稀有度
  `seeders` 上限）✓。
- **P2（确认 §2 schema 后）**：把 §2 全字段落进 m-team 解析 → SiteInfo/ManagedView 扩展 →
  obs_torrent/obs_account 扩列 → 遥测事件属性扩展；并把 `timesCompleted` 热度项加入评分。**一次成型**。
- **P3（数据足量后）**：离线分析 → 云端参数下发与应用。
