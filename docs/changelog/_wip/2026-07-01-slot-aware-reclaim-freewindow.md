---
date: 2026-07-01
branch: feat/platform-hardening
type: feature
scope: core/scoring, orchestrator, config
guideline_changed: true
---

# 账号级 50 槽感知回收 + 清槽外僵尸 + 全站限免囤官方大种 + 连接集中度

多智能体讨论+模拟（3 策略师 × 3 对抗模拟 → 综合）后落地的选种/保种策略升级，对应用户三项诉求。

## 做了什么

### 任务1：非官方瘦身（槽感知回收 + 清僵尸）
- `scoring.rs` 新增账号级 50 槽感知（纯逻辑）：`regular_slot_cutoff`（非官方按 `S·rarity` 降序取第
  `visible=50−nonmanaged` 名，与准入 `admit_bonus` 同源）、`slot_bonus_multiplier`（软坍缩 [floor,1]，
  `SLOT_COLLAPSE_RATIO=0.7` 抗边界抖动）、`bonus_value_slotted`/`value_slotted`/`value_per_gb_slotted`。
- `select_reclaim` 加 `bonus_cutoff` 参（=0 回归旧行为）：槽外非官方魔力价值坍缩→ bn_rank 垫底→ 零上传即最先删。
- 新增 `select_slot_prune`：**独立清「槽外零魔力 + 零上传（<`ZOMBIE_UPLOAD_KEEP`0.10，在传的保住=保上行）+
  做种≥`ZOMBIE_PROTECT_RECENT_SECS`(6h，只给新种证明能上传的短窗)」僵尸**，不依赖容量压力，覆盖 passive
  大盘（bonus_only）。每下载器每轮封顶 `PRUNE_CAP_PER_CYCLE=15` 逐轮收敛。
  （real 机队实测做种时长 max≈3.9d、仅 7 个 ≥3d：原 3d recency 会护住几乎全部种致清僵尸零命中，故非官方
  僵尸 recency 缩到 6h；官方新囤 churn 免死另用 `HOARD_PROTECT_RECENT_SECS=3d`，仅 `plan_placement` 保护官方。）
- `reclaim_account` 重构为**账号级两遍**：Pass1 聚合全下载器在管 + 算账号级 cutoff；Pass2 逐下载器 =
  空间压力(仅 active) ∪ 清僵尸(含 passive，受 `prune_out_of_slot_regulars` 门控，默认开)。
- `relative_admission::from_views` 的 `base_pool_desc` 改为**仅非官方**入池（官方走独立池，不虚抬普通准入门槛）。

### 任务2：全站限免囤官方大种
- 启用现成 `free_window`（`data/config.yaml`）：窗口 `[1782835200,1783094400)`=北京 2026-07-01~07-04；
  override 调 `bonus_pull 0.8 / strictness_floor 12 / share_cap 15 / add_cap 30 / discover_pages 6`。
- **核心路由修复** `classify_kind`（纯逻辑）：限免期官方种强制判 Bonus → 经 `weight_bias` 路由进 bonus_only
  的 6TiB 大盘（否则命中上行规则被塞进 prefer_upload、大盘白留）。
- 新囤保护：`EvictGuard.protect_recent_secs`——`plan_placement` 中做种 <3d 的官方 victim 免死（防刚囤被换出 churn）。

### 任务3：连接效率 / 抗排队
- `concentration_value = sat(size,40GB)` 作 `plan_placement` 有价值 victim 间的**次级 tie-break**
  （`CONC_RECLAIM_WEIGHT=0.05`，同等每GB价值优先保大种=省连接/少队列槽，绝不翻转真实价值差）。
  证伪并放弃了「反转删除方向/大种优先删」的方案（三份模拟：count-cap 下对连接是 wash 且会留巨型僵尸）。

## 为什么
- 非官方堆到 151（>50 槽，约 100 个产零魔力却占空间）：根因是回收 `bonus_value` 用每GB率、对 50 槽无感知。
- 全站限免 3 天：一切免费，付费门控无关，是囤官方大种刷后续魔力的窗口，但需修官方→bonus_only 路由才不白干。
- 连接数：每GB魔力相同时大种更省连接、更不易被排队。

## 影响的文件 / 范围
- `crates/core/src/scoring.rs`（+6 常量 +7 函数 +`select_reclaim` 签名 +6 测试）
- `crates/core/src/relative_admission.rs`（from_views 仅非官方入池）
- `crates/app/src/orchestrator/mod.rs`（`classify_kind`、`EvictGuard` 扩、`plan_placement` 槽感知+集中度+新囤免死、
  `evict_guard`/`try_*_evict` 透传 cutoff、scan 算 cutoff、`reclaim_account` 账号级重构、`PRUNE_CAP_PER_CYCLE`）
- `crates/app/src/config/mod.rs` + `main.rs`（`DownloaderConfig.prune_out_of_slot_regulars` 默认 true）
- `data/config.yaml`（启用 free_window）
- `docs/guidelines/selection-algorithm.md`（§5.2/§5.2.1/§6.1/§6.2/§6.3）

## 注意事项 / 后续（待测报告）
- 清僵尸首轮在真实 151 非官方上的删除量：靠 15/轮逐 reclaim tick 收敛（~8 轮）。**先观察 reclaim 日志/审计**
  确认删的是槽外零上传僵尸、未误伤在传种/官方/新囤。
- `ZOMBIE_UPLOAD_KEEP=0.10` 是瘦身 vs 保上行折中；若限免期误删在传 free 种偏多可上调 0.15。
- 限免结束（07-04 00:00）后 free_window 自动失效，官方大种转 half/full 由 monitor 重新核验改档；这批种由
  槽感知 + 官方保护闸决定去留（官方永久受保护、不被 prune）。

## 规范同步（guideline_changed = true）
- `docs/guidelines/selection-algorithm.md`：新增 §5.2 `classify_kind` 限免官方路由、§5.2.1 全站限免窗口、
  §6.1 账号级 50 槽感知软坍缩、§6.2 清槽外僵尸、§6.3 连接集中度次级 tie-break。
