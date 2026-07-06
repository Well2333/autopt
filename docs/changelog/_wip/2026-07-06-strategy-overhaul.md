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

## 文档同步（本次提交）
- `docs/guidelines/selection-algorithm.md`：§2.3/2.4 评分公式、§5.3 长期饱和、§5.5 预算/先验/告警、
  新增 §5.8 扫描两档 / §5.9 死种预筛 / §5.10 冷却台账、§6 reclaim_eligible 守卫、§7 tuning 第四组。
- `docs/guidelines/architecture.md`：cron 任务清单/配置分层表加 deep_scan_cron、deep_scan_pages、
  inflight_horizon_hours；可丢弃瞬态清单加冷却台账与 saturated_since。
- `docs/guidelines/refresh-tiers.md`：DlCache 结构与 §5 补 saturated_since 维护、吞吐饥饿三重判据。
- `docs/sites/mteam/README.md`：限频节补两档扫描日请求预算核算（480/天）。
- `README.md`：核查无 scan_cron/配置字段样例，无需改。
