---
date: 2026-07-01
branch: feat/platform-hardening
type: feature
scope: core, orchestrator
guideline_changed: true
---

# 付费种下载量/分享率保护策略（规则1-4）+ 过期免费转档 + 限免期自洽

## 做了什么（用户 4 规则，经多智能体设计评审后落地）
- 新增纯逻辑模块 `crates/core/src/paid_protection.rs`（可单测）：`projected_add_ratio` / `paid_add_allowed`
  / `is_paused_paid` / `decide_paused_paid` + 3 常量（PAID_ADD_SAFETY_FACTOR=2.0 / CONTINUE_RATIO_FLOOR=1.0
  / LOW_PROGRESS_DELETE=0.5）。
- **规则1（加种投影门控）**：scan_account 累加「已在管未下完付费种」剩余下载量；加付费种前投影
  `U/(D + 2×(本种+已在管付费剩余))`，< min_ratio 则不加（逐候选累加收紧预算）。用 UserStats 的 uploaded/downloaded
  （scan 保留整份 profile 写 account_profile）。
- **规则2（暂停付费种生命周期）**：monitor 对「付费+未下完+分享率门未过」的种 `decide_paused_paid`：
  进度<50%→删止损（受 MAX_AUTO_DELETE_PER_CYCLE=5 封顶）；≥50% 且 `U≥D+剩余`（下完分享率仍≥1）→续下（解限）；
  否则维持停载，交回收（select_reclaim/select_slot_prune 按魔力评分）删/留，上传增长后下轮可转续下。
- **规则3（全局闸）**：存在被暂停付费种时 `has_paused_paid` 并入 paid_ok → 本轮禁止一切付费种添加；清理后自解除。
- **规则4（免费强下）**：仍在免费期的种永不停载、走 DLFORCE 强制下载——经核实为现状，守住 need_download_pause
  只在 free 到期停免费种、加种门只挡非免费。
- **过期免费转档兜底**：monitor 改档时，无新鲜站点缓存确认的**已到期免费**（dlrate_free_<过期ts> / 过期 free_until）
  保守改判 dlrate_full → 进入付费生命周期（解决"过期免费·停载"永久卡死的 Motown 类边角）。
- **限免期自洽**：monitor 计 `fw_active`（本站点类型 free_window）；窗口内**永不判免费到期、不转 full**（全站免费=一切皆免），
  免费种照常强制下载。窗口结束后转档恢复。

## 为什么
- 用户：开付费下载时须按下载量/分享率投影决定能否加付费种；被暂停付费种按进度/魔力删留；存在暂停付费种则禁加付费；
  免费种永不暂停而强制下载。防止付费种拖垮分享率、清理下不动的僵尸付费种。

## 影响的文件 / 范围
- `crates/core/src/paid_protection.rs`（新建）、`crates/core/src/lib.rs`
- `crates/app/src/orchestrator/mod.rs`（scan 累加+投影门控+逐候选；monitor U/D+生命周期状态机+过期免费转档+fw_active 门）

## 注意事项 / 后续（待测/已测）
- 已真机验证：milet(29%)/Motown(20.7%) 等过期免费转付费后 <50% 被规则2止损删除；规则3 门（先按暂停付费、
  清理后按分享率 3.12<10）正确挡付费加种；限免期内 →full 转档=0（fw_active 门生效）。
- 已知性质：规则1 的 2× 系数意味着分享率须**高于** min_ratio 且有余量才能加付费种；ratio 恰等 min_ratio 时加不进
  （默认 min_ratio=10 通常有余量）。若要在下限仍能加，由用户下调 min_ratio，不擅改系数。
- U/D 新鲜度：account_profile 缓存 5min + scan 每轮刷新；分享率骤降最长约 5min 滞后，逐轮收敛纠正。
- 过期免费转 full 依赖"无新鲜缓存"判定；限免期已用 fw_active 门排除，非限免期若种实际被续免费，扫描会刷新缓存改回。

## 规范同步（guideline_changed = true）
- `docs/guidelines/selection-algorithm.md`：新增 §5.7「付费种下载量/分享率保护（规则1-4）」段，含投影公式、
  生命周期状态机、全局闸、免费强下与限免期自洽、过期免费转档兜底。
