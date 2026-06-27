# 自适应规则模板 + 逐种 ROI 学习闭环（设计）

> 日期：2026-06-28　分支：feat/mvp
> 背景：用户指出「应用推荐」的规则模板只是套固定 GB 预设，忽略下载器真实空间/带宽与 m-team 机制，
> 毫无意义。要求结合「下载器情况（上下带宽、可用空间、冗余缓存）+ m-team 机制 + 历史数据」重设计。
> 用户决策：① 新建逐种 ROI 追踪；② 模板用「自适应 rhai 表达式」承载真实状态阈值。
> 沟通约定：应用推荐无需用户看懂每个细节，讲清大致逻辑即可。

## 总体逻辑（给用户的「大致逻辑」）

推荐规则不再写死「体积 ≤ 80GB」这类常数，而是写成**引用实时状态的表达式**，每次扫描按
当下的下载器空间/带宽/free 窗口自动判定；同时系统持续记录每个托管种的**真实上传产出**
（魔力按公式估算并用账号实际增量校准），把高产特征喂回评分、把低产种子优先回收。
严格度滑条只调「选择性」（要多热门/多大/多稀有、每轮加几个），不再决定死数字。

## A. 自适应模板（运行态注入 + rhai）

### A1 运行态上下文注入
扫描候选求规则时，把每账号聚合的下载器真实状态合并进候选 JSON 再 evaluate：
- `headroom_gb` = Σ max(0, capacity_cap − 托管已用) + extra_buffer_bytes（可用头寸，GB）
- `free_gb` = Σ free_space（GB）
- `cap_gb` = Σ capacity_cap（GB）
- `dl_mbs` = Σ 下载限速（MB/s，字节制；0=未知/不限）
- `concurrency` = 当前正在下载的种子数（free 窗口竞争估算）

注入对 dry-run 也生效；状态未知时给**安全默认**（headroom/free 取大值、dl_mbs=0=不约束），
保证 rhai 不因缺变量报错。集中在 `RuntimeCtx{..}` + `enrich_ctx(v,&rt)`。

### A2 模板表达式（recommend() 产 rhai 规则）
严格度 `s∈[0,1]` 烘焙为常数 L/S/小时/比例；空间与带宽留作实时变量：

- **刷上行**（吃上传=要有人下、能在 free 窗口内下完、别占满盘）：
  `is_free && free_remaining_secs > <Hh>*3600 && leechers >= <L>
   && size_gb <= headroom_gb * <fUp>
   && (dl_mbs <= 0 || size_gb <= dl_mbs * free_remaining_secs / 1024.0 * 0.7 / (concurrency + 1.0))`
  - `<L>` 1..12、`<Hh>` 1..24、`<fUp>` 0.30..0.03（严格→更小）。
- **刷魔力**（魔力∝体积×稀有×时间，仅前 50 名计入）：偏好**大 + 冷门**：
  `is_free && free_remaining_secs > <Hh>*3600
   && size_gb >= <Mmin> && seeders <= <S>
   && size_gb <= headroom_gb * <fBn>`
  - `<Mmin>` 1..30GB、`<S>`（做种人数上限，稀有度）从 ~∞(宽松) 收到小值(严格)、`<fBn>` 0.45..0.10。
  - 官种走独立无上限池：评分阶段加权，不在准入里硬筛。

`max_add_per_cycle` 由**下行带宽**决定（已改），并受 free_gb 头寸再夹一层。

## ⚠️ 方向修订（2026-06-28，用户进一步指示）

放弃「本地立刻建 ROI 机器学习闭环」，改为**长期数据驱动**：

1. **上行核心变量修正**：刷上行主要看**做种人数(seeders)+下载人数(leechers)**的此消彼长
   （非体积/带宽为主）。已实现：`scoring::swarm_competition = 1/(1+seeders/10)` 进 candidate_score。
   魔力相关变量**尚不明确**，需靠数据积累后分析。
2. **先本地长期记录**：已实现 `observe.rs` + `obs_torrent`/`obs_account` 表，每小时快照群体+实测产出。
3. **可选匿名遥测 + 云端调参（待定/需确认平台与数据范围）**：
   - 愿意分享的用户：opt-in 把**匿名化、非隐私**特征上报到免费分析平台；可从云端拉取经长期
     分析调教后的**参数组合**。
   - 不愿分享的用户：继续用**当前简单固定权重**（默认）。
   - **平台定为 PostHog Cloud**（用户无自托管资源 → 选成熟托管免费档）：免费 100 万事件/月、内置
     SQL 分析 + 导出、**特征开关/远程配置同档免费**可直接做「云端参数下发」。
   - **双区择优**（用户定）：EU + US 各建一个项目，客户端按可达性/延迟择优上报与拉参；分析离线合并两项目。
   - **遥测走已配置代理**（network scope `telemetry`），便于大陆经代理稳定收发。
   - **不变量**：默认关闭，未 opt-in 绝不外发；上报前剔除一切隐私（站点用户名/IP/凭据/种子名）。

   **已实现（基础）**：`config::TelemetryConfig{enabled=false,region="auto"}` + `ProxyScopes.telemetry`；
   `telemetry.rs`（双区端点 + `probe()` 可达性自检 + `pick_best()` 择优，仅 HTTP 探测、不外发数据）；
   `GET /api/telemetry/probe`；「全局」页「匿名遥测与云端调参（实验）」折叠区（opt-in 开关默认关 +
   区域偏好 + 「测试可达性」按钮 + 数据范围说明）。
   **待接（需先建好 2 个 PostHog 项目、拿到写入 key）**：`/batch/` 事件上报（匿名特征、按周期批量）、
   `/flags/` 云端参数拉取与应用、随 observe 采样触发上报。

下面 B 节为「原 ROI 闭环」设计，保留作参考，实际按上面修订执行（评分/回收用简单权重，
学习交给离线分析+云端）。

## B.（原案·参考）逐种 ROI 追踪 + 反馈闭环

### B1 采样与存储
新表 `torrent_roi(account, tid, hash, size, first_seen, last_ts, last_uploaded,
up_rate_bps, est_bonus_rate, category, leechers0, seeders0)`。
后台采样（复用分级刷新 T3/独立低频）：读各托管种 `uploaded`/`seeding_time` →
`up_rate = Δuploaded / Δt`；`up_value = uploaded / (size_gb * seeding_day)` 类性价比。
魔力：按 `estimate_bonus_rate` 估每种速率；账号 `bonus` 实际增量 / Σ估算 → 求**校准系数**，
回乘修正估算（让模型贴近真实账号魔力增长）。

### B2 反馈（评分加权 + 回收优先）
- **回收**：`select_reclaim` 的上行维度由「当前 upspeed」升级为**实测 up_rate/up_value**
  （历史真实产出），低者优先删；魔力维度用校准后的估算。
- **评分（选种）**：候选无自身历史 → 按**特征桶**（体积带 × 做种人数带 × 分类）聚合历史 up_value，
  作为 `candidate_score` 的一个乘子，偏向历史高产特征。冷启动（无桶数据）退化为现有评分。

## 范围与阶段
- Phase A（本次）：运行态注入 + rhai 自适应模板 + recommend 重写 + 单测 + 浏览器核查。
- Phase B（随后）：ROI 表 + 采样 + 校准 + 回收/评分接入 + 单测。

## 不变量 / 安全
- m-team API Key 不外泄、不过量调用；非托管同站种子绝不动。
- 运行态缺失给安全默认，rhai 不报错；模板对空下载器仍可用。
- 回收仍受保护标签 + H&R 约束（§retention/§hnr 不变）。
