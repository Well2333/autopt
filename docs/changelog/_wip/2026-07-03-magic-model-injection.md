---
date: 2026-07-03
branch: feat/platform-hardening
type: refactor
scope: core/site/app
guideline_changed: true
---

# 站点专属逻辑从 `crates/core` 解耦为站点适配器注入

## 做了什么
- 新增 `crates/core/src/magic.rs`：`MagicModel`（`rarity_coeff`/`rarity_decay`/`time_half_weeks`/`official_premium`/`regular_slot_cap`）+ 方法 `rarity`/`time_factor`/`official_multiplier` + `MagicModel::mteam()`（=历史 m-team 精确标定）+ `Default=mteam`。
- `scoring.rs`：删除硬编码的 `SQRT2`/`OFFICIAL_PREMIUM`/`REGULAR_SLOT_CAP` 常量与私有 `rarity`/`time_factor`/`official_multiplier`。所有用到这三原语/槽容量的函数改接收 `&MagicModel` 并转调 `m.*`（estimate_bonus_rate、base_bonus_contribution、value(_per_gb)(_slotted)、candidate_score、bonus_value(_slotted)、regular_slot_cutoff、slot_bonus_multiplier、magic_retainable、select_reclaim/force_seed/slot_prune、should_sacrifice_official、steady_regular_vpg、reclaim_eligible_guarded）。
- `relative_admission.rs`：`Portfolio::from_views` 与 `admit` 增 `&MagicModel`。
- `model.rs`：删除 `official_from_name()` 与 `Discount::parse()`（`Discount` 枚举与 is_free/upload_multiplier 留 core）。
- `SiteAdapter` trait 增 `magic_model()`（默认 `MagicModel::default()`）与 `official_from_name()`（默认 false）；`MTeamAdapter` 实现为 m-team 标定/规则。折扣解析移入 `mteam.rs` 私有 `parse_discount`。
- `app`：orchestrator 三大方法从 `SiteAdapter::magic_model()` 取一次 `magic` 并注入 scoring/plan_placement/evict 链；`assemble` 增 `&dyn SiteAdapter` 参数走 `official_from_name`；http 仪表盘/torrents 同步。

## 为什么
- 站点标定（魔力公式常量、官方组识别、折扣串格式）本是 m-team 专属，不该写死在站点无关的 core（CLAUDE.md §9 依赖抽象/注入）。

## 影响的文件 / 范围
- core: magic.rs(新)、lib.rs、scoring.rs、relative_admission.rs、model.rs
- site: lib.rs、mteam.rs
- app: orchestrator/mod.rs、orchestrator/assemble.rs、http.rs

## 注意事项 / 后续
- **行为逐位一致**：m-team 标定 = 原公式；数值断言（rarity(1)≈2.4142、time_factor(4 周)≈0.9、official ×1.25 等）原样通过。
- `cargo test --offline` 全绿：228 passed / 0 failed。
- core 已无 m-team 专属魔力常量/识别规则/折扣解析硬编码（√2/系数仅在 `MagicModel::mteam()`）。

## 规范同步（guideline_changed = true）
- 更新 `docs/guidelines/site-adapter.md`：新增 `magic_model()`/`official_from_name()` 注入点与「折扣解析属站点、不放 core」约定。
