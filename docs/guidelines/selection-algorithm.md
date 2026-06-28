# 一级规范：autopt 选种 / 评分 / 准入算法（as-is）

> 单一事实源（CLAUDE.md §1）。本文描述 autopt **当前**的选种全链路：m-team 魔力公式反推、评分
> （`scoring.rs`）、组合反馈式动态准入（`relative_admission.rs`）、推荐向导模板（`recommend.rs`）、调参
> （`tuning.rs`）、配额拆分与运行态门控（上行饱和 / 50 槽 / free 窗口）、以及回收的双维度双排行选删。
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

## 1. 反推的 m-team 魔力公式（官方 wiki 确证）

每小时做种魔力：`B = 50·(2/π)·arctan(A/L)·(1+P/100)`，常数 `L=300, T0=4周, N0=7`：
- 基础池 `A = Σ_{前50} f_time(T)·S·f_rare(N)`，其中 `f_time = 1−10^(−T/T0)`、
  `f_rare = 1 + √2·10^(−(N−1)/(N0−1))`。**基础做种只计前 50 个种子**。
- 官方独立池（无 50 限、体积超线性）`P = √(Σ_{官方} f_time·f_rare·S^1.5)`（%）。

**排序/准入的关键化简**：`arctan` 与外层 `√` 都是**全局共同因子，在「谁更值得」排序里约掉** →
准入/排序只用内层键：
- 基础魔力键 `a = S · rarity(N)`（`scoring::base_bonus_contribution`）。
- 官方魔力键 `q = S^1.5 · rarity(N)`（`scoring::official_bonus_contribution`，非官方=0）。
- 时间因子 `f_time` 对长期做种 ≈1，暂略（待 ManagedView 加 age 字段后精确化）。

稀缺因子 `rarity(seeders) = 1 + √2·10^(−(N−1)/6)`（`scoring::rarity`）：独种(N=1)≈2.414 最大，7 人≈1.14，
13+ 趋于下限 1。来源见 `docs/sites/mteam.md` §B。

## 2. 评分（`crates/core/src/scoring.rs`，精排）

### 2.1 候选评分 `candidate_score(mv, w, base_saturated)`
扫描时给候选打「优秀度」分，越高越值得下。三分量按账号 `Objective` 权重 `ScoringWeights` 综合：
- **上传预期** `predicted_upload_value`（见 §2.3）。
- **魔力贡献**：`(base + official)/BONUS_NORM`，`base = S·rarity`、`official = OFFICIAL_K·S^1.5·rarity`
  （`bonus_parts`）。`base_saturated=true`（账号同站做种≥50）时非官方基础项乘 `SATURATED_BASE_FACTOR=0.25`
  折扣——此时再加非官方种几乎不增基础魔力，价值转向官方加成与上传量。`BONUS_NORM=120`、`OFFICIAL_K=0.5`
  为归一/加权魔法常数（待数据定标后精确化）。
- **免费分** `free_credit`：`0.6 + 0.4·sat(free_remaining, 24h)`（仅 free 种），free 窗口越长越高。
- 复用 `w_sat` 抑制「无人下载」的种（leechers=0 时按 `sat(seeders,50)` 惩罚）。

**偏好大体积、冷门、官方种（集中优于分散）、2xfree 优于 free、free 优于付费、长 free 窗口优于短。**

### 2.2 综合价值分 `value(mv, w)`（回收用，见 §6 的另一套排名口径）
`w_up·上传速率(log 归一) + w_bonus·estimate_bonus_rate + w_free·free_credit − w_sat·饱和惩罚 −
w_idle·闲置惩罚`。`value_per_gb = value / size_gb` 用于以旧换新的「单位空间收益」比较
（`plan_placement`）。

### 2.3 预测口径上传价值 `predicted_upload_value(mv)`
`sat(leechers, 8) · swarm_competition(seeders) · discount.upload_multiplier()`，其中竞争因子
`swarm_competition = 1/(1+seeders/10)`（独种=1.0、10 人≈0.5）。候选与在管**同口径**（都只用
seeders/leechers/discount，不用实测 upspeed），供动态准入公平比较且**冷启动友好**。

### 2.4 上传潜力 `upload_potential(mv)` 与高潜力门槛
`sat(leechers,8) · upload_multiplier · sat(size_gb,30)`——又热又大（最好 2xfree）才得高分。常量
`HIGH_UPLOAD_POTENTIAL = 0.5` 是「动用额外缓存容量收种」与「上行饱和破例」的门槛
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
  **删掉**——大+冷门自然 `a=S·rarity` 高，由动态准入挤进前 50 体现。
- `up_size`/`bn_size` 按容量比派生并夹范围；`max_add_per_cycle` 按**下行带宽**派生（加种=要下载，受下行
  约束；上行另有独立饱和门控），再受严格度削减。

## 4. 组合反馈式动态准入（`crates/core/src/relative_admission.rs`）

候选不再用固定阈值，而是**相对当前持仓**判定（用户要求）。每轮扫描从在管视图派生 `Portfolio`
（基础贡献降序池 `base_pool_desc`、占 50 槽的非托管做种数 `nonmanaged_seeds`、在管预测上行价值
`up_predicted`）。严格度 + `RecommendTuning` 派生 `RelParams`：

- **刷魔力 `admit_bonus`**：候选基础贡献 `a=S·rarity` 须挤进在管基础池前 `bonus_rank_target` 名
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

### 5.2 添加分类
对每个候选：仅匹配 `upload_rules`→刷上行；仅匹配 `bonus_rules`→刷魔力；**同时匹配→刷魔力**；都不匹配→
不准入。分类**仅用于添加阶段，不持久化绑定种子**。

### 5.3 上行饱和门控（对刷上行候选）
某下载器「接受」刷上行候选需：容量可放下 **且** 平滑上行 `up_ema < upload_saturation_pct × up_limit`
（默认 90%，平滑 EMA 见 `refresh-tiers.md`）。按权重级联逐个下载器尝试，都饱和才放弃。
`upload_potential ≥ HIGH_UPLOAD_POTENTIAL(0.5)` 的**极高价值种破例**（无视饱和）。刷魔力候选不受影响。

### 5.4 50 槽门控（对刷魔力候选）
账号同站做种总数（托管 + 非托管，非托管保守按非官方计名额）≥ 50 即 `base_saturated`，基础做种魔力饱和。
此时**挡净新增的非官方刷魔力候选**（`official` 破例，无 50 上限超线性）；占满后靠以旧换新（trade-up）用
更优魔力种换掉更劣的，名额保持 ~50。

### 5.5 free 窗口下载可行性 `free_window_fits`
有限期 free 种须有较大把握在剩余 free 时间内下完，否则跳过（避免下到一半 free 过期、已下部分计入下载量
浪费）。悲观假设下载带宽在 `competitors+1` 个种子间均分、留 30% 安全余量。

### 5.6 空间放置与以旧换新（`alloc.rs` + `plan_placement`）
1. `alloc::select`：在「不删旧种即可放下」者中选 `weight−填充率` 最大者。
2. 放不下 → `try_passive_evict`：删「单位空间收益严格低于候选」的旧种把 `used+size` 压回 `cap` 内
   （防抖动护栏：仅新种严格更优才换；未达 H&R 的旧种受保护不可删）。
3. 仍放不下且**候选上传潜力 ≥ HIGH_UPLOAD_POTENTIAL** → `try_burst_evict`：删尽更劣旧种后剩余部分借用
   `extra_buffer_bytes` 突发缓存先收下（每轮仅给最优的一个新种），之后回收继续清理至 cap 内。普通种宁可
   不收，不浪费稀缺突发空间。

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
`reclaim_eligible` 守卫：protected 永不回收、未满足 HnR 不回收（除非 allow_break_hnr）。

## 7. 选种预算调参（`crates/core/src/tuning.rs`）

`RecommendTuning` 集中存放过去散落的魔法数字（每轮加种数、模板硬约束、动态准入名次/分位/裕度），每字段
`#[serde(default)]`，**默认值 = 历史硬编码值**（行为不变）。存于 `config` blob，经 `/api/config` 改 JSON
即生效、无需重编译。`clamped()` 把各值夹到安全范围防错配。三组：① 每轮加种数（按下行带宽）② 上行/魔力
模板硬约束 ③ 组合反馈式动态准入参数。

## 8. 不变量 / 安全

- m-team API Key 不外泄、不过量调用；**非托管同站种子绝不动**（不删/不计空间，但计 50 槽与魔力）。
- 回收始终受保护标签 + H&R 约束（§6）。
- 评分/准入信号「不确定如何加权」的一律只进本地观测、不硬编（云端调参已弃）。
