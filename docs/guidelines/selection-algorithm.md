# 一级规范：autopt 选种 / 评分 / 准入算法（as-is）

> 单一事实源（CLAUDE.md §1）。本文描述 autopt **当前**的选种全链路：站点魔力模型的消费契约（§1，
> 站点无关）、评分（`scoring.rs`）、组合反馈式动态准入（`relative_admission.rs`）、推荐向导模板（`recommend.rs`）、调参
> （`tuning.rs`）、配额拆分与运行态门控（上行饱和 / 50 槽 / free 窗口 / 在途预算 / 死种预筛 / 冷却台账）、
> 扫描两档结构（浅高频 / 深低频）、以及回收的双维度双排行选删。
> 整体架构见 [`architecture.md`](./architecture.md)；数据分级刷新见 [`refresh-tiers.md`](./refresh-tiers.md)。
> 合并并取代 `specs/2026-06-27-downloader-refresh-tiers.md` 与
> `specs/2026-06-28-adaptive-templates-and-roi.md` 的选种相关内容（云端遥测部分已移除）。

## 0. 收益经济学：上传量 vs 魔力（两条相互张力的收益）

- **上传量（实际流量）**：仅当有 peer 从你这下载时才产生。偏好「有 leechers 且自己是少数做种者」的
  free/2x 种；新种/热种 leechers 多。
- **魔力 / 做种积分**：约正比于 `体积 × 做种时长 × 稀缺加成`，**做种人越少加成越高**。大体积、少人做种、
  长期持有的种积分最高，但往往没什么实时上传流量。

二者矛盾：追上传要热种（人多→你边际份额低）；追魔力要冷门大种（没实时流量）。autopt 在二者间权衡，并把
**添加与回收解耦**（添加按分类配额选谁加；回收只看种子**当前实时价值**，不看它当初按什么加进来）。

## 1. 站点魔力模型的消费契约（站点无关）

autopt **不内建任何具体站点的魔力公式**。每个站点提供一个「做种魔力模型」，autopt 只从中消费少数
**站点无关的排序键**，供评分（§2）与准入（§4）使用；具体某站点如何标定这些键，是站点适配层与
`docs/sites/<站点>/` 的职责，不属于本规范。

autopt 消费的抽象量：

- **基础魔力键 `a`**（`scoring::base_bonus_contribution`）：单个种子的基础做种贡献，随**体积**与
  **稀缺度**（做种人越少越高）递增。多数站点对基础做种设**名额上限**（如「只计贡献最高的前 N 个」），
  触发 §5.4 的饱和逻辑。
- **官方（特权池）加成**（`scoring::official_multiplier` / `estimate_bonus_rate` 的官方部分）：站点对
  「官方/特权」种子的额外加成，通常**不占基础名额上限**、更值得长期保留。
- **稀缺度 `rarity(seeders)`**：通用「冷门加成」概念——独种加成最大、做种人越多越趋近下限 1；具体函数
  形式（指数、常数）由**站点标定**。
- **时间/种龄因子**：新种贡献偏低、长期做种趋于饱和（≈1）的通用概念；具体半衰参数由站点标定，长期做种
  可近似略去。

**为何只用单种内层键**：站点的每小时总魔力通常是「各单种贡献之和」再经一个**全局单调变换**（如饱和
函数、平方根包络）。这类外层变换对所有在管种子是**共同因子，在「谁更值得」的相对排序里约掉**，故准入/
排序只需比较单种内层键，无需在 autopt 里复现站点的完整总量公式。

> **具体某站点（如 m-team）的魔力总公式、全部常量（饱和/时间/做种人数参数、稀缺指数、官方加成量级、
> N 个基础做种上限等）与标定，见 [`docs/sites/mteam/README.md` §B](../sites/mteam/README.md#b-做种魔力魔力值公式与选种策略)。**
> 本规范只描述 autopt 如何**消费**任一站点的魔力模型，可用 m-team 作举例，但不把某站点的公式当作全局规范本身。

## 2. 评分（`crates/core/src/scoring.rs`，精排）

### 2.1 候选评分 `candidate_score(mv, w)`
扫描时给候选打「优秀度」分，越高越值得下。三分量按账号 `Objective` 权重 `ScoringWeights` 综合：
- **上传预期** `predicted_upload_value`（见 §2.3）。
- **魔力贡献**：单种魔力估值 `estimate_bonus_rate`（= 基础魔力键 `a` × 时间因子 × 官方乘子）归一到与
  上传/免费可比的尺度（除以 `BONUS_NORM`）。官方种带**有界溢价乘子** `official_multiplier = 1+OFFICIAL_PREMIUM`
  （体积对魔力线性，非超线性独立池）。`BONUS_NORM`/`OFFICIAL_PREMIUM` 是 autopt 自身的评分归一/加权常数
  （在 `scoring.rs`，待数据定标）。**「基础做种仅前 N 计」不在评分里拍平**，而由准入侧 `admit_bonus`
  强制（§4，官方 bypass）——此时再加低价值非官方种挤不进基础名额，价值自然转向官方加成与上传量。
- **免费分** `free_credit`：`0.6 + 0.4·sat(free_remaining, 24h)`（仅 free 种），free 窗口越长越高。
- 复用 `w_sat` 抑制「无人下载」的种（leechers=0 时按 `sat(seeders,50)` 惩罚）。

**偏好大体积、冷门、官方种（集中优于分散）、2xfree 优于 free、free 优于付费、长 free 窗口优于短。**

### 2.2 综合价值分 `value(mv, w)`（回收用，见 §6 的另一套排名口径）
`w_up·上传速率(log 归一) + w_bonus·estimate_bonus_rate + w_free·free_credit − w_sat·饱和惩罚 −
w_idle·闲置惩罚`。`value_per_gb = value / size_gb` 用于以旧换新的「单位空间收益」比较
（`plan_placement`）。

### 2.3 预测口径上传价值 `predicted_upload_value(mv)`
`sat(leechers, 8) · src_avail(seeders) · swarm_competition(seeders) · discount.upload_multiplier()`：

- **源可用性因子 `src_avail = sat(seeders, 2)`**：0 源 = 0 分——没有完整源既下不完也几乎传不出去
  （2026-07-06 用 3.5 天观测数据实证：0 完整源阶段上传 ≈ 0）。
- **竞争因子 `swarm_competition = 1/(1+seeders/10)`**（10 人≈0.5）：源越多、你的边际份额越低。
- 二者相乘使峰值落在 **s≈3~8**，与实证甜点区一致（s=3~20 且 leechers 高的组，24h 上行是 s≤2 组的
  ~6 倍）。旧公式独种=1.0 最高，会把「抢 0/1 源新种」当最优——实证恰好相反；且晚 15 分钟等源确认
  的进场代价 <5%，抢跑并无收益。

候选与在管**同口径**（都只用 seeders/leechers/discount，不用实测 upspeed），供动态准入公平比较且
**冷启动友好**。

### 2.4 上传潜力 `upload_potential(mv)` 与高潜力门槛
`sat(leechers,8) · sat(seeders,2) · upload_multiplier · sat(size_gb,30)`——又热、又大、**且有源**
（最好 2xfree）才得高分。常量 `HIGH_UPLOAD_POTENTIAL = 0.4`（随源可用性因子引入由 0.5 同标定下调，
门槛实际严格度不变）是「动用额外缓存容量收种」与「上行饱和破例」的门槛
（≈很热的大体积 free 或中等热度 2xfree 大种）。

> 注：`msUp`、外部评分、置顶等「不确定如何加权」的信号**当前只进本地观测采集**，不硬编入评分，靠后续
> 本地分析定权重（云端调参已弃）。`timesCompleted` 的对数热度项待 ManagedView 扩字段时并入评分（准入阶段
> 已用 `completed`，见 §3）。

### 2.5 优化目标预设 `Objective` / 权重
`Balanced`（出厂默认，上传与魔力并重）、`MaxUpload`（重 `w_up`/`w_free`、高饱和/闲置惩罚）、`MaxBonus`
（重 `w_bonus`、轻惩罚）。编排里：刷上行类候选用 `MaxUpload` 权重、刷魔力类用 `MaxBonus` 权重各自择优；
放置/回收用 `Balanced`。

## 3. 推荐向导模板（`crates/app/src/recommend.rs`）

按账号一次生成「刷上行」+「刷魔力」**两套**准入规则（普通结构化规则，存进账号 `upload_rules`/
`bonus_rules`，可在高级里查看/微调）。模板**只留绝对硬约束**；「需求多少/体积多大/多冷门」这类**相对好坏
交动态准入**（§4）。所有阈值读 `RecommendTuning`（默认=历史硬编码值），随严格度 0–100 收紧：

- **刷上行**（两条，任一命中即准入）：
  - 规则 A「当前有人下」：`is_free && free_remaining > up_free_h && leechers≥1 && size_gb ≤ up_size`，外加
    Rhai 竞争比 `leechers * K ≥ seeders`（K 随严格度 20→3，整数乘法规避 int×float）。
  - 规则 B「已证明热门」：`is_free && free_remaining > up_free_h && completed ≥ C && size_gb ≤ up_size`
    （C 随严格度 30→600；不加竞争比，因此刻 leechers 可能少）。
- **刷魔力**（一条）：`is_free && free_remaining > bn_free_h && size_gb ≤ bn_size`。体积下限/稀有度上限
  **删掉**——大+冷门自然基础魔力键 `a` 高，由动态准入挤进前 50 体现。
- `up_size`/`bn_size` 按容量比派生并夹范围；`max_add_per_cycle` 按**下行带宽**派生（加种=要下载，受下行
  约束；上行另有独立饱和门控），再受严格度削减。

## 4. 组合反馈式动态准入（`crates/core/src/relative_admission.rs`）

候选不再用固定阈值，而是**相对当前持仓**判定（用户要求）。每轮扫描从在管视图派生 `Portfolio`
（基础贡献降序池 `base_pool_desc`、占 50 槽的非托管做种数 `nonmanaged_seeds`、在管预测上行价值
`up_predicted`）。严格度 + `RecommendTuning` 派生 `RelParams`：

- **刷魔力 `admit_bonus`**：候选基础魔力键 `a`（§1）须挤进在管基础池前 `bonus_rank_target` 名
  （满槽看第 N 名门槛 ×(1+margin)；未满槽任何正贡献放行；**官方种走独立无上限池直接放行**；非托管做种数
  占据池底名额、抬高门槛；非托管占满目标名次则非官方候选无位可进）。
- **刷上行 `admit_upload`**：候选 `predicted_upload_value` 须超过持仓预测价值的 `up_quantile` 分位
  ×(1+margin)。**冷启动旁路**：持仓样本 < `min_portfolio`(默认 5) 时直接放行，退回静态模板裁决。
- 严格度调参（`RelParams::derive`）：名次目标 50→35、上行分位 0→0.30、裕度 2%→20%。margin 提供死区抗抖动。
- 9 个纯函数单测覆盖边界（满/未满/官方/非托管/分位/冷启动/抖动死区）。

## 5. 配额拆分与运行态门控（编排，`orchestrator/mod.rs`）

### 5.1 配额滑动条 `upload_share`（账号级，0–100%）
把每轮 `max_add` 按「上行:魔力」比例拆两类（`AccountConfig::quota_split`，四舍五入）。各类在自己配额内按
自己权重评分择优。**某档归 0 即禁用该类**：禁用其准入规则（不加该类），并在回收里剔除该维度（§6）。

### 5.2 添加分类（`classify_kind`）
对每个候选：仅匹配 `upload_rules`→刷上行；仅匹配 `bonus_rules`→刷魔力；**同时匹配→上行优先**（种子按
上传价值轮替，下载不被 50 槽准入卡住）；都不匹配→不准入。分类**仅用于添加阶段，不持久化绑定种子**。
**全站限免例外**：`fw_active && official && bn_ok` → 强制判**刷魔力**——限免期一切免费、付费门控无关，目标
是把官方大种经 `weight_bias` 路由进 `bonus_only` 大盘下载器囤起来供后续刷魔力；否则官方命中上行规则会被塞进
`prefer_upload` 下载器、大盘白留（见 [`free_window.rs`](../../crates/core/src/free_window.rs)）。

### 5.2.1 全站限免窗口（`free_window`，用户设定时间）
`site_types[].free_window` 由**用户设定 unix 时间窗**决定是否生效（零误判、零额外 API）。**按站点类型独立**：
限免是**单个站点**的事件（m-team 开限免不代表别站也开），故该配置落在**站点类型级**（与 `scan_cron`/
`include_adult` 同层），绝不能放 `global` 根——否则加了多个平台会被一起误判限免。scan/dashboard/monitor
三处都按账号所属站点类型 `cfg.site_type(&acct.kind).free_window` 独立取窗口。窗口内：搜索发现更激进
（多翻 `discover_pages` 页大体积 + 一页最冷门）；策略叠加 `apply_override`（权重向 MaxBonus 拉 `bonus_pull`、
放宽严格度、压低上行配额 `share_cap` 把名额让给魔力、加大 `add_mult/add_cap`、放宽 free 下载门控 `relax_fit`）。
配合 §5.2 的官方→Bonus 路由，实现「限免囤官方大种」。**向后兼容**：旧配置里的 `global.free_window` 在
`load_config` 里由 `migrate_legacy_free_window` 抢救、复制到全部站点类型并告警（否则 serde 会静默丢弃）。
限免期下载可行性统一走 §5.5 的全局字节预算 + 需求感知实测吞吐（`apply_override` 传剩余秒 `deadline_secs`，
临期 taper 加大 free 放行同时不超预算）。

### 5.3 上行饱和门控（对刷上行候选）
某下载器「接受」刷上行候选需：容量可放下 **且** 平滑上行 `up_ema < upload_saturation_pct × up_limit`
（默认 90%，平滑 EMA 见 `refresh-tiers.md`）。按权重级联逐个下载器尝试，都饱和才放弃。
`upload_potential ≥ HIGH_UPLOAD_POTENTIAL(0.4)` 的**极高价值种破例**（无视饱和）。刷魔力候选不受影响。

**长期饱和只换不进**：`DlCache.saturated_since` 记录各盒**连续**上行饱和的起点（T1 采样时维护，见
refresh-tiers §5）；账号内**所有**已设上行限速的盒连续饱和 **≥24h** → 取消上述「极高价值破例」，进入
只换不进。原因：上行管道已长期灌满，破例再塞新种只会稀释现有热种的连接份额，不产生净增上传；等现有
热种自然衰减、饱和解除后破例自动重开。

### 5.4 50 槽门控（对刷魔力候选）
基础做种上限（m-team 为前 50，见 sites/mteam §B）由**准入侧** `admit_bonus` 强制、而非评分里的饱和折扣：
账号同站做种总数（托管 + 非托管，非托管保守按非官方计名额）挤满目标名次后，非官方刷魔力候选须严格更优
才准入（`official` 破例，走独立无上限池）；名额占满后靠以旧换新（trade-up）用更优魔力种换掉更劣的，名额保持 ~50。

### 5.5 有限期 free 下载可行性：全局字节预算 + 需求感知实测吞吐（`core/bandwidth.rs`）

有限期/限免 free 种须有较大把握在剩余 free 时间内下完，否则跳过（避免下到一半 free 过期、已下部分计入
下载量浪费，或临期堆一堆下不完的僵尸）。**判据 = 全局字节预算**（替代旧「每种独立公平份额 ÷ 竞争人头 ×
多个 <1 因子连乘」的过悲观模型——低带宽 + 数十竞争者时会把大种全拒）：

`已承诺剩余字节(在下 + 本轮已加) + 本种 ≤ 有效下行速率 × min(剩余 free 秒, 消化视界) × 余量(0.8)`
（纯函数 `bandwidth::byte_budget(rate, deadline, horizon)`）

- **消化视界 `tuning.inflight_horizon_hours`**（默认 4h，夹 [1,48]）：预算时间轴的统一上限。**无期限
  候选（付费/官方、无限期 free）也受视界约束**——旧逻辑对它们完全没有字节门，一轮可无限堆在途；长
  deadline 候选同样不再按「还有 3 天」透支预算。视界的含义是「几小时内消化得完才准进」——扫描每 15
  分钟一轮，在途积压没必要也不应该超过几小时的量。
- **`dl_committed` 只计有源在途**：活跃下载中 `seeders>0 或 availability≥1` 的种才算已承诺需求；无源
  种的 remaining 另计为 `unsourced`、不算需求——没源根本下不动、不占下行管道，计入会虚高 committed、
  误挡真正下得动的候选，也会污染吞吐饥饿判定（见下）。
- **有效下行速率 = 需求感知实测封顶**（`bandwidth::effective_dl_rate`）：`if committed ≥ 名义限速×60s
  { min(名义限速, 近1h实测下行EMA) } else { 名义限速 }`。`committed`（在途未下完字节）作快/慢盒判别：
  空闲快盒 committed≈0 → 用名义限速不误伤（「下得快所以没在下」）；有 backlog 却跑不快的盒 → 按实测封顶
  （「下不动所以没在下」）。**病根修复**：旧逻辑直接用配置 `dl_limit` 当带宽，对「限速远高于真实吞吐」的盒
  （网络/连接预算受限的 NAS）高估容量几十~上百倍 → 限免期猛加一堆下不完。数据源 = `DlCache.dl_ema_disp`
  最长档（1h，见 refresh-tiers）。
- **大种 seeder 先验**：>20GiB 且做种 <5 且有下完期限 → 跳过（挑能快下完的）。**不再豁免刚发布新种**
  ——「新种源稍后会长出来」的赌注对 20GiB+ 不划算：赌错即几十 GiB 白下，而实证晚一两轮等源确认的
  进场代价 <5%。
- **临期收尾（monitor）**：距窗口结束按 `remaining_at` 判「明显下不完」（剩余/下速 > 窗口剩余×1.5、进度<90%）
  → 停载（限速≈1B/s + THROTTLED）腾带宽给下得完的；**窗口内绝不删**（删了释放字节预算→同种被 scan 重新加回）；
  窗口结束由「过期 free 转 full → 付费规则2 删低进度」自愈（见 §5.7）。
- **吞吐饥饿告警**（`bandwidth::is_throughput_starved`，边沿触发/每小时一次/重启安全）**三重判据全部
  满足才报**：①**有源** backlog 大（committed 用上述有源口径——无源在途另计，不构成「下不动」的证据）；
  ②近 1h 平滑均速(EMA) < 名义限速的 1/10；③实测 < **绝对速度地板 5MiB/s**（`STARVED_ABS_FLOOR_BPS`）
  ——实测 ≥5MiB/s 一律不算「下不动」。绝对地板修复「名义限速填得越高越容易误报」：名义值是用户随手
  填的上限、不是承诺吞吐，纯相对判据会把正常满速的盒报成故障。**告警文案如实**：称「近 1h 平滑均速
  (EMA)」并注明无源在途另计；归因按概率给三层（swarm 供给有限属常态 / 非托管任务占带宽 / 网络异常），
  **不再指控 max_connec 连接预算不足**——代码从未读过该值、该归因已被实测证伪。

### 5.6 空间放置与以旧换新（`alloc.rs` + `plan_placement`）
1. `alloc::select`：在「不删旧种即可放下」者中选 `weight−填充率` 最大者。
2. 放不下 → `try_passive_evict`：删「单位空间收益严格低于候选」的旧种把 `used+size` 压回 `cap` 内
   （防抖动护栏：仅新种严格更优才换；未达 H&R 的旧种受保护不可删）。
3. 仍放不下且**候选上传潜力 ≥ HIGH_UPLOAD_POTENTIAL** → `try_burst_evict`：删尽更劣旧种后剩余部分借用
   `extra_buffer_bytes` 突发缓存先收下（每轮仅给最优的一个新种），之后回收继续清理至 cap 内。普通种宁可
   不收，不浪费稀缺突发空间。

### 5.7 付费种下载量/分享率保护（规则1-4 及 1.5，纯逻辑 `core/paid_protection.rs`）

付费种（非免费，下载消耗下载量）会压低分享率 `ratio=U/D`（U/D=账号累计上传/下载，来自站点 profile UserStats）。
规则（用户定，多智能体设计评审；规则 1.5 为 2026-07-06 追加）：

- **规则1 加种投影门控**：加付费种前算投影 `U/(D + PAID_ADD_SAFETY_FACTOR(2.0)×(本种 + 已在管未下完付费剩余))`，
  `< min_ratio` 则不加。scan 逐候选累加（每加一付费种收紧下一个预算）。`paid_add_allowed()`。
- **min_ratio 软件强制地板 2.0**（用户 2026-07-06 定，`PAID_MIN_RATIO_FLOOR`/`effective_paid_min_ratio`）：
  生效下限一律 `max(paid_min_ratio, 2.0)`，旧「0=不设下限」语义废除；**只在使用处钳制、绝不改写用户存档值**
  （教训：软件下限 ≠ 替用户改配置）。scan 与 monitor 全部经 `AccountConfig::paid_min_ratio_eff()` 取值。
- **规则1.5 上传冗余门**（`paid_surplus_ok`）：账号累计上传 − 累计下载须**严格大于** `paid_min_surplus_gb`
  （**账号级配置**，默认 100 GiB，0=不启用）才允许付费下载。这是分享率之外的**绝对量**安全垫——分享率高
  但基数小的新号（如 U=20G/D=2G，ratio=10）经不起一个大付费种的下载量冲击，规则1 的比例投影挡不住这种情形。
  加种（scan 求 paid_ok）与监控续下（monitor）同口径；**监控侧 profile 缓存冷（U=D=0）时不据此收紧**，
  防冷启动把在下付费种误停。
- **规则2 暂停付费种生命周期**（monitor，`decide_paused_paid`）：进度 `< 0.5` → 删止损（受 `MAX_AUTO_DELETE_PER_CYCLE=5` 封顶）；
  `≥ 0.5` 且 `U ≥ D+剩余`（下完分享率仍 ≥1）→ 解限续下（即便当前 ratio<min_ratio）；否则维持停载，交回收（§6 的
  `select_reclaim`/`select_slot_prune` 按魔力评分）删/留，上传增长后下轮可转续下。两阈值刻意不同：加种门用 `min_ratio`、
  续下门用硬 `CONTINUE_RATIO_FLOOR=1.0`。
- **规则3 全局闸**：存在被暂停付费种（`is_paused_paid`=非免费+THROTTLED+未下完）→ 本轮 `paid_ok=false` 禁一切付费加种；清理后自解除。
- **规则4 免费强下**：仍在免费期的种永不停载、走 DLFORCE 强制下载（`need_download_pause` 只在 free 到期停免费种；加种门只挡非免费）。
- **过期免费转档兜底**：monitor 改档时，无新鲜站点缓存确认的**已到期免费**（`dlrate_free_<过期ts>`/过期 `free_until`）
  保守改判 `dlrate_full` → 进入付费生命周期（免除"过期免费·停载"永久卡死）。
- **限免期自洽**：monitor 计 `fw_active`（本站点 free_window）；窗口内**永不判免费到期、不转 full**（全站免费=一切皆免），免费种照常强制下载；窗口结束恢复。

### 5.8 扫描两档：浅高频 + 深低频（`core/free_window.rs::search_plans_for`，`ScanDepth` 枚举）

「接新种」要时效（分钟级）、「挖冷门存量大种」要广度（翻多页）但存量变化极慢——旧的单档 3 pass 每
15 分钟全跑，既浪费请求又只覆盖大免费种前 100 名、冷门稀缺 pass 还只在限免窗口才有。拆成两档 cron：

- **浅扫**（`scan_cron`，默认每 15 分钟）：每区 2 pass——①最新发布 `CREATED_DATE DESC` p1（接新种基本盘）；
  ②站点默认排序 p1（商城限免等置顶/推荐发现）。
- **深挖**（`deep_scan_cron`，默认 `0 37 */2 * * *` 每 2h、刻意错开浅扫时点；**空串=关闭拆分、回退全量**）：
  每区 6~7 pass，按魔力/上传两条收益线设计（依据 2026-07-06 确证的 m-team 搜索 API 能力——`teams`
  官方组过滤与 `LEECHERS` 排序，见 [sites/mteam §A](../sites/mteam/README.md)）：
  1. **官方·最大**（`official_only + SIZE DESC` p1）：魔力核心——官方种体积超线性、无 50 槽上限；
     其中非免费部分由付费门（§5.7）裁决，免费官方直接收。
  2. **官方·最冷门**（`official_only + SEEDERS ASC` p1）：稀有价值（rarity）最准的挖法——官方组几乎
     不断源，避开全站冷门页的 0 源垃圾。
  3. **需求最热**（`LEECHERS DESC` p1）：上传量最佳代理，挖「发布已久仍被抢」的老热种（不在浅扫
     「最新」覆盖面里）。
  4. **免费·最大**（`FREE + SIZE DESC` p1..`deep_scan_pages`，默认 3 页）：大体积免费种覆盖前 N×100 名。
  5. **不限折扣·最大**（`SIZE DESC` p1）：**仅账号付费门全过（paid_ok）时追加**——挖大付费种；关付费时
     其结果注定全被挡，干脆不发这次请求。为此 **paid_ok 的求值移到搜索之前**（深挖轮据它决定 pass 集）。

  > **全站 `SEEDERS ASC` pass 已废弃**（初版拆分的「冷门稀缺常态化」设计）：实测第 1 页几乎全是
  > 0 源死种、被死种预筛（§5.9）全扔，等于白烧请求；冷门挖掘改走官方组（pass 2）——官方种几乎不断源，
  > 冷门排序才真正命中「稀缺加成高且下得动」的目标。
- **手动扫描 / dry-run** 用 Full（历史 3 pass 全集），一次看全便于调试。
- **限免窗口内**：浅扫轮改跑激进全集（多页大体积 + 最冷门），深挖轮跳过（避免重复）；窗口内请求量不变。
- **两档共用同一函数体**：预筛/准入/预算/放置全套门每轮都完整跑——深挖不是「宽松版扫描」，只是搜索面不同。

请求预算（2 区，非限免）：原 3 pass×2 区×96 轮/天 = **576 搜索/天** → 浅 2×2×96 = 384 + 深
6~7 pass×2 区×12 轮 = 144（关付费）~168（开付费），合计 **528~552/天**，仍低于拆分前；同时大免费种
覆盖 100→300 名，新增官方组（魔力核心）与需求热度（上传代理）两个挖掘维度。配置分层：`site_type.deep_scan_cron` /
`deep_scan_pages`，账号级 `deep_scan_cron` 覆盖（null=继承站点类型）。调度：tick jobs 增加 `deep_scan`
（cron 无效或空串=不排班）。

### 5.9 死种预筛与体积门（`core/deadseed.rs::undownloadable_on_search`）

选种前排除「根本下不动」的候选（无完整源信号，如 seeders=0）——事后删远贵于事前不加：复盘 144 次死种
删除共白下 541GiB，其中 s≤2 的占 78%。新种宽限：发布 <30 分钟的 0 源种放行（源可能还没上来）——但
**>20GiB 的 0 源种不享受宽限**（`DeadParams.fresh_grace_max_bytes` 默认 20GiB）：大种赌错的代价是几十
GiB 白下 + 一次下载令牌，等 1~2 轮扫描（15~30 分钟）确认真实源再收即可（实证晚进场代价 <5%）；小种
宽限保留（赌错代价小、抢首发仍有价值）。在库死种（零下载/过慢/无完整源）由监控侧事后检测删除，删除
计入 §5.10 冷却台账、6h 内不重新准入。

### 5.10 删加死循环防护：运行态冷却台账（`app/state.rs::RecentKind`，内存瞬态）

**病根**：删种（死种/回收/付费止损）后该 tid 立刻重新出现在搜索结果里、再次通过准入 → 加回来 → 再删
——曾 72h 白下 305GiB；另有 tid 解析不出（下载器 comment 为空）的在库种因 tag 去重失效被反复重加
（曾单种 72h 重加 212 次，每次白耗一次 m-team 下载令牌）。防护 = 进程内「最近加过/删过」台账（可丢弃
瞬态、重启即清，符合无状态原则——冷却是软保护，丢了最多多试一次）：

| 类别 | 冷却期 | 挡什么 |
|---|---|---|
| 死种删除 | 6h | 刚被判死的种短期不重新准入（源结构不会几分钟内变好） |
| 回收删除 | 24h | 被以旧换新/回收删掉的种不与新候选反复对换抖动 |
| 付费止损删除 | 24h | 止损后不再花下载量重蹈覆辙 |
| 已加台账 | 48h | 挡「tid 解析不出的在库种」被反复重加（tag 去重的兜底） |

配套修复：qBittorrent `add()` **校验响应体**——HTTP 200 但 body 为 `Fails.` 判失败（旧逻辑当成功，
产生「以为加上了」的幽灵状态）；加种被拒（已存在）也记入已加台账。回收侧的对应守卫见 §6
`reclaim_eligible`。

## 6. 回收：双维度实时价值 + 双排行取低移除（`scoring::select_reclaim`）

回收**与添加完全解耦**、**不参与账号偏好比例**，只看种子当前实时价值。对一个下载器内全部在管种子算两
维度，用**排名**（非原始分，避免量纲不可比）决定移除：

- **上行价值 `upload_value`** [0,1)：`0.6·sat(upspeed,1MB/s) + 0.4·sat(upload_per_gb,1)`——当前在不在传 +
  单位空间累计上传。
- **魔力价值 `bonus_value`** [0,1)：`sat(estimate_bonus_rate / size_gb, 2)`——大/冷/官方/久则高。

`up_rank`/`bn_rank` 各自降序排名 → `keep_rank = min(up_rank, bn_rank)`（在**任一**排行靠前即被保护）。
仅在需腾空间时，从**不受保护**（非 protected）且**不违反 H&R**（或 `allow_break_hnr`）的种子里，按
`keep_rank` **从大到小**（两榜都靠后者最先）累计删，腾够即停；同 `keep_rank` 按体积降序次级排序。
**某档归 0 例外**：`use_upload`/`use_bonus` 关掉对应维度，仅按另一维度排序移除（与 §5.1 一致）。
**`reclaim_eligible` 守卫**（一切回收路径——select_reclaim / 清僵尸 / 冷种轮替 / `plan_placement`
victim——的共同咽喉）：

- protected 永不回收；未满足 HnR 不回收（除非 allow_break_hnr）；
- **活跃下载中的未完成种绝不做 victim**：删它=已下部分全白费，且释放的字节预算会让同类候选再进来，
  正是「删加死循环」（72h 白下 305GiB）的能量来源；**已停载（THROTTLED/暂停）的未完成种仍可回收**
  ——付费止损与免费到期清理依赖此路径；
- **刚完成 <6h 免死**（`EVICT_PROTECT_RECENT_SECS`=21600）：刚下完还没来得及产出上传就被换出 = 纯烧
  下行。`ManagedView` 为此新增 `progress` / `download_halted` 字段。

被删/被加的 tid 同时进入运行态冷却台账（§5.10），冷却期内不重新准入，闭合「删 ↔ 加」两侧。

### 6.1 账号级 50 槽感知（软坍缩，`regular_slot_cutoff` / `slot_bonus_multiplier`）

非官方魔力**仅前 50 计**（官方 bypass、独立无上限），排在 51+ 名的非官方产**零魔力**。原 `bonus_value`
用每GB魔力率、对 50 槽无感知——槽外种每GB分照样高、被当高价值保护，导致非官方无限堆积。现把「账号级
50 槽名次」注入回收价值：

- `regular_slot_cutoff(views, 50, nonmanaged)`：对**非官方**在管种按基础魔力键 `a`（`base_bonus_contribution`，§1）
  降序，可见槽 `visible = 50 − nonmanaged`，返回第 `visible` 名之值（槽未满→0=不坍缩；非托管占满→+∞=全坍缩）。
  **与准入侧 `admit_bonus` 的 `base_pool_desc[visible-1]` 同源**，闭合「准入↔回收」环——能被准入进槽的回收
  侧认它有魔力，挤不进的视其魔力为 0。cutoff 用**全账号**在管+非托管一起算（50 槽是账号级，非按下载器）。
- `slot_bonus_multiplier(mv, cutoff)` [floor,1]：官方恒 1；`ratio = base_bonus_contribution/cutoff`，≥1→1、
  ≤`SLOT_COLLAPSE_RATIO`(0.7)→`OUT_OF_SLOT_BONUS_FLOOR`(0)、之间线性（**软过渡**抗第 49/50 名边界抖动）。
- 回收价值改用 `bonus_value_slotted` / `value_per_gb_slotted`（魔力项 × 乘子）：`select_reclaim` 末参
  `bonus_cutoff`（=0 完全回归旧行为）、`plan_placement` 的 victim 过滤/排序均用槽感知价值。

### 6.2 清「槽外零魔力零上传僵尸」（`select_slot_prune`，含 passive、不依赖容量压力）

`passive` 下载器（如 bonus_only 大盘）空闲时 `select_reclaim`/`plan_placement` 都不触发，槽外僵尸永不清。故
新增**独立清理 pass**：`select_slot_prune` 选「非官方 && 可回收 && 槽感知乘子已坍缩到 floor（明显槽外零魔力）
&& `upload_value < ZOMBIE_UPLOAD_KEEP`(0.10，**在传的一律保住=保上行**) && 做种时长 ≥ `ZOMBIE_PROTECT_RECENT_SECS`
(6h，只给新种证明能上传的短暂窗口——非官方槽外零魔力种几小时跑不出上传即轮替)」，按(上行升, 体积降)删
（最死最大者先删，腾空间最快），每下载器每轮封顶 `PRUNE_CAP_PER_CYCLE`(15)。注：官方新囤另有 3d churn 免死
（`HOARD_PROTECT_RECENT_SECS`，仅 `plan_placement` 中保护官方 victim，与非官方僵尸 recency 分开）。
`reclaim_account` 重构为账号级两遍：Pass1 聚合所有下载器在管 + 算账号级 cutoff；Pass2 逐下载器 =
空间压力(仅 active) ∪ 清僵尸(**含 passive**，受下载器开关 `prune_out_of_slot_regulars`，默认开)。

### 6.3 连接集中度次级 tie-break（`concentration_value`，任务：省连接/抗排队）

每GB魔力相同时，1 个大种 = 1 组 peer 连接，N 个小种 = N 组连接 + N 个队列槽。故 `plan_placement` 的 victim
排序主键 = 槽感知每GB价值（升序），**次键 = `CONC_RECLAIM_WEIGHT`(0.05)·`concentration_value = sat(size,40GB)`**：
仅在近似相等时决定（大种键更高→更晚被换出=同等价值优先保大种），权重远小于典型 value_per_gb、**绝不翻转真实
价值差**（高上传小种仍胜出）。删除维度（`select_reclaim`/清僵尸）保持体积降序（腾空间最快，僵尸零价值不给大者免死）。

### 6.4 冷种换热种：上传盒的广度保持轮替（`select_cold_rotation`）

**上行满速靠「广度」**：上传速率 = 各活跃上传连接的 per-peer 速率之和 → **同时有 leecher 的种越多、上传连接
越多、越可能喂满上行**。故上传盒（`preference=PreferUpload`）的策略核心是「装满高上传潜力的种、并保持广度」。

- **触发（swap-driven，绝不缩广度）**：仅当 `preference=PreferUpload` **且接近装满**才执行；**有空位时绝不删
  冷种**——冷种可能稍后回暖，删了反而缩小可服务池、损广度；有空位应靠 scan 继续**加**热种填满（fill）而非删（trim）。
  「接近装满」两条任一：
  1. **字节**：托管字节 ≥ capacity_cap × 0.85。
  2. **种子数**：种子总数（含非托管）+ 2 ≥ 该下载器 **active 上限**。autopt 默认按字节管理，但 qBit 有自己的
     队列上限（`queueing_enabled` + `max_active_torrents`/`max_active_uploads` 取更紧者），种子数一旦逼近它，
     再加只会排队不做种。此上限**从下载器实时读**（`Downloader::active_torrent_limit`，qBit 读 `/app/preferences`；
     非 qBit 后端 default None 降级），**不做配置字段**——它是 qBit 的权威设置，抄进 config 会漂移（架构 §2.1
     单一事实源）。**仅上传盒读取/用它**；魔力盒靠多持种赚魔力，种子数从不作为其删种理由。
- **选删（`select_cold_rotation`）**：删「当前无人下 `leechers==0` + 几乎不产上传 `upload_value < 0.10` +
  做种 ≥ 24h（`COLD_ROTATE_PROTECT_RECENT_SECS`）」的冷种，**即便仍在 50 魔力槽内**（上传盒优先上行而非
  死抱有魔力却没人下的种）。较 §6.2 清僵尸多要求 `leechers==0`（更强「无需求」证据）、去掉「槽外」要求
  （也清槽内冷种）。官方 / 未满 H&R / 受保护 / 新种(<24h) 一律排除；按(上行升, 体积降)排序，每轮每盒封顶 5。
- **与 §6.2 区别**：清僵尸(§6.2)治 bonus 大盘的「槽外零魔力零上传」堆积（不依赖容量、含 passive）；冷种换热种(§6.4)
  治**上传盒**的「有魔力但当前没人下」占位（依赖容量压力、仅 active、仅 PreferUpload）。二者删除集去重。

## 7. 选种预算调参（`crates/core/src/tuning.rs`）

`RecommendTuning` 集中存放过去散落的魔法数字（每轮加种数、模板硬约束、动态准入名次/分位/裕度），每字段
`#[serde(default)]`，**默认值 = 历史硬编码值**（行为不变）。存于 `config` blob，经 `/api/config` 改 JSON
即生效、无需重编译。`clamped()` 把各值夹到安全范围防错配。四组：① 每轮加种数（按下行带宽）② 上行/魔力
模板硬约束 ③ 组合反馈式动态准入参数 ④ 在途预算消化视界 `inflight_horizon_hours`（默认 4h，夹 [1,48]，
见 §5.5）。

## 8. 不变量 / 安全

- 站点 API 凭据（如 m-team API Key）不外泄、不过量调用；**非托管同站种子绝不动**（不删/不计空间，但计 50 槽与魔力）。
- 回收始终受保护标签 + H&R 约束（§6）。
- 评分/准入信号「不确定如何加权」的一律只进本地观测、不硬编（云端调参已弃）。
