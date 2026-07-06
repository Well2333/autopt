# WIP：策略层改造（feat/strategy-overhaul，临时草稿，合并时收敛为正式一条）

2026-07-06。基于 3.5 天真实观测数据的实证复盘（0 完整源阶段上传≈0；甜点区 s=3~20 且 leechers 高，
24h 上行是 s≤2 组 ~6 倍；晚 15 分钟进场代价 <5%；144 次死种删除白下 541GiB、s≤2 占 78%），对选种/
预算/回收/告警/扫描做一轮系统性纠偏。Rust 全部改完、测试全过；文档已同步（见下）。

## A. 选种/评分（core/scoring.rs、core/deadseed.rs）
- `predicted_upload_value` / `upload_potential` 引入源可用性因子 `sat(seeders,2)`：0 源=0 分，与竞争
  因子相乘峰值落 s≈3~8（对齐实证甜点区，废除「独种最优」的旧假设）。`HIGH_UPLOAD_POTENTIAL` 0.5→0.4
  （同标定等效值）。
- 死种预筛 `undownloadable_on_search` 加体积门：>20GiB 的 0 源种不享受 30 分钟新种宽限
  （`DeadParams.fresh_grace_max_bytes` 默认 20GiB）；小种宽限保留。
- 大种 seeder 先验（>20GiB 且 seeders<5 且有下完期限 → 跳过）不再豁免刚发布新种。

## B. 在途预算（core/bandwidth.rs、core/tuning.rs）
- 新纯函数 `bandwidth::byte_budget(rate, deadline, horizon)`：预算 = 有效速率 × min(期限, 消化视界) × 0.8。
  消化视界 = 新 tuning 字段 `inflight_horizon_hours`（默认 4h，夹 [1,48]）；无期限候选（付费/官方、
  无限期免费）也受视界约束（原来完全没有字节门）。
- `dl_committed` 只计有源（seeders>0 或 availability≥1）活跃下载；无源 remaining 另计 unsourced、不算需求。

## C. 回收保护与冷却（删加死循环修复：72h 曾白下 305GiB）
- `reclaim_eligible`（一切回收路径共同咽喉）：活跃下载中的未完成种绝不做 victim；已停载(THROTTLED/暂停)
  的未完成种仍可回收；刚完成 <6h 免死（`EVICT_PROTECT_RECENT_SECS`=21600）。ManagedView 新增
  progress / download_halted。
- 运行态「最近加过/删过」冷却台账（state.rs `RecentKind`，内存瞬态）：死种删 6h / 回收删 24h /
  付费止损 24h 冷却内不重新准入；「已加台账」48h 挡空 comment 在库种重复加（曾单种 72h 重加 212 次）。
- qBittorrent `add()` 校验响应体：200 + "Fails." 判失败；加种被拒(已存在)也记入已加台账。

## D. 告警去谎化（core/bandwidth.rs）
- `is_throughput_starved` 三重判据：有源 committed backlog + 近 1h EMA < 名义 1/10 + 实测 < 绝对地板
  5MiB/s（`STARVED_ABS_FLOOR_BPS`，修「名义限速越高越易误报」）。
- 文案重写：删除写死的「max_connec 连接预算不足」指控（代码从未读该值、实测证伪）；如实称
  「近 1h 平滑均速(EMA)」、注明无源在途另计、归因三层按概率给。

## E. 上行长期饱和只换不进（app/cache.rs）
- DlCache 新增 `saturated_since`（T1 维护连续饱和起点）；账号内全部已设限速盒连续饱和 ≥24h →
  取消极高价值破例，只换不进（热种衰减后自动重开）。

## F. 扫描两档拆分（core/free_window.rs `ScanDepth`、app/config、tick jobs）
- 新配置：`site_type.deep_scan_cron`（默认 `0 37 */2 * * *`，空串=关闭回退全量）、
  `site_type.deep_scan_pages`（默认 3）、`account.deep_scan_cron`（null=继承）。
- 浅扫（scan_cron 每 15min）：2 pass/区 = 最新 CREATED_DATE DESC p1 + 站点默认排序 p1。
  深挖（每 2h）：FREE·SIZE DESC p1..3 + SEEDERS ASC p1（冷门稀缺常态化）。手动/dry-run 用 Full。
  限免窗口内浅扫跑激进全集、深挖跳过。两档共用同一函数体（全套门每轮完整跑）。
- 请求量：576 → 480 搜索/天（−17%），大免费种覆盖 100→300 名。tick jobs 增加 deep_scan。

## G. 深挖 pass 集重设计（core/free_window.rs `search_plans_for`，第二轮）
- 依据新确证的 API 能力（见 H），废弃初版「FREE·SIZE p1..N + 全站 SEEDERS ASC」，改为每区 6~7 pass：
  ①官方·最大 official_only+SIZE DESC p1（魔力核心：体积超线性、无 50 槽上限，非免费部分由付费门裁决）；
  ②官方·最冷门 official_only+SEEDERS ASC p1（rarity 最准挖法，官方几乎不断源）；③需求最热 LEECHERS
  DESC p1（上传量最佳代理，挖发布已久仍被抢的老热种）；④FREE·SIZE DESC p1..deep_scan_pages(3)；
  ⑤不限折扣·SIZE DESC p1（**仅 paid_ok 时追加**，关付费不发）。
- **全站 SEEDERS ASC 废弃原因**：第 1 页几乎全是 0 源死种、被死种预筛全扔，白烧请求。
- paid_ok 求值移到搜索之前（深挖轮据它决定是否发付费 pass）。
- 请求量/天（非限免）：浅 384 + 深 6~7×2×12 = 144~168 → 合计 528~552，仍低于拆分前 576。

## H. m-team 搜索 API 新确证能力（2026-07-06 前端源码+最小实测）
- sortField 全集 CREATED_DATE/SIZE/SEEDERS/**LEECHERS**/NAME/**TIMES_COMPLETED**（无效值明确报错不静默回落）；
  **teams 过滤** `teams:["9","44"]`（字符串数组）=只返回官方组；discount 支持单档精确匹配。
- `SearchQuery`/`SearchPlan` 新增 `official_only` 字段，mteam 适配器翻译成 teams，不支持的站点忽略。

## I. 付费下载规则 1.5：上传冗余门（core/paid_protection.rs `paid_surplus_ok`）
- 账号累计上传−累计下载须**严格大于** `paid_min_surplus_gb`（新**账号级**配置，默认 100 GiB，0=不启用）
  才允许付费下载。分享率之外的绝对量安全垫——高分享率但基数小的新号经不起大付费种冲击。
- 加种与监控续下同口径；监控侧 profile 缓存冷（U=D=0）时不据此收紧（防冷启动误停在下付费种）。

## J. RSS 调研结论（不接入，记入站点知识防重复调研）
- rss.m-team.cc 每 item 仅 guid(=tid)/title/link/description/pubDate/category，无 seeders/leechers/折扣/
  enclosure；sign 是对全部查询参数的签名（改参数即失效，须回站点重新生成）；teams 过滤搜索 API 也有。
- 结论：拿到 tid 仍须回 API 补全字段，减负为负；官方组日产仅 ~49 种，15 分钟浅扫已够——**不接入**。

## 文档同步（本次提交）
- `docs/guidelines/selection-algorithm.md`：§2.3/2.4 评分公式、§5.3 长期饱和、§5.5 预算/先验/告警、
  新增 §5.8 扫描两档 / §5.9 死种预筛 / §5.10 冷却台账、§6 reclaim_eligible 守卫、§7 tuning 第四组。
- `docs/guidelines/architecture.md`：cron 任务清单/配置分层表加 deep_scan_cron、deep_scan_pages、
  inflight_horizon_hours；可丢弃瞬态清单加冷却台账与 saturated_since。
- `docs/guidelines/refresh-tiers.md`：DlCache 结构与 §5 补 saturated_since 维护、吞吐饥饿三重判据。
- `docs/sites/mteam/README.md`：限频节补两档扫描日请求预算核算（480/天）。
- `README.md`：核查无 scan_cron/配置字段样例，无需改。

## 文档同步（第二轮：G–J）
- `docs/guidelines/selection-algorithm.md`：§5.8 深挖 pass 集按 G 重写（含全站 SEEDERS ASC 废弃说明、
  paid_ok 前置）、请求预算 480→528~552；§5.7 补规则 1.5 上传冗余门。
- `docs/sites/mteam/README.md`：新增「搜索排序与过滤能力全集」节（sortField 全集/teams/discount，
  2026-07-06 确证）；新增「RSS 订阅（已调研，不接入）」节；日请求预算更新为 528~552/天。
- `docs/guidelines/architecture.md`：配置分层表账号级补付费保护组（`allow_paid_download`/`paid_min_ratio`/
  `paid_min_surplus_gb`）。

## K. 付费保护分享率下限的软件地板（第三轮，含一次事故与回滚）
- `paid_min_ratio` 增加**软件强制地板 2.0**（`PAID_MIN_RATIO_FLOOR`/`effective_paid_min_ratio`）：
  生效值一律 `max(配置, 2.0)`，「0=不设下限」废除；scan/monitor 全部走 `paid_min_ratio_eff()`；
  WebUI 输入 min=2、低于 2 的存档值提示"按 2 生效"。**钳制只在使用处做，绝不改写用户存档配置。**
- 事故记录：实现前曾误把用户线上配置 paid_min_ratio 10→2（把"软件下限"错当"改配置"），窗口内误加
  1 个 53.9GiB 半价付费种（已下 7.05GiB≈折 3.5GiB 下载量）——配置已回滚为 10、误下种已连数据删除。
