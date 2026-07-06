---
date: 2026-07-01
branch: feat/platform-hardening
type: fix
scope: config, orchestrator, http, web, core
guideline_changed: true
---

# 全站限免 free_window 作用域从 global 迁到站点类型级 + 在管种子加站点/下载器筛选

## 做了什么
- **作用域修复(核心)**：`free_window` 从 `GlobalConfig` 移到 `SiteTypeConfig`（`site_types[].free_window`）。
  限免是**单个站点**的事件，放全局会让多站点被一起误判限免。scan(`orchestrator:382`)/dashboard(`http.rs:190`)/
  monitor 三处改按账号所属站点类型 `cfg.site_type(&acct.kind).free_window` 独立取窗口。
- **向后兼容迁移垫片**：`load_config` 新增 `migrate_legacy_free_window`——从原始 YAML 抢救旧 `global.free_window`，
  复制到**全部站点类型**（忠实保留旧「全站」行为）并 `warn` 告警（否则 serde 会静默丢弃、限免设置无声消失）。
  含 2 个单测。
- **WebUI**：free_window 编辑器从「全局设置」根移入「全局设置 → 站点类型」每个站点类型卡（enabled + 时段
  datetime-local⇄unix + 生效中指示）。Global 页删除原独立分类与辅助函数。
- **在管种子筛选**：Torrents 页新增**站点类型 + 下载器**分面筛选（动态按数据生成，>1 取值才显示，与既有
  折扣/官方/来源/状态分面同一 OR-within/AND-across 逻辑）。
- **free_window_fits relax 修正**（评审 Important）：限免期只去掉 30% 安全余量，**仍保留竞争带宽均分**，避免
  大种因假设独占满速被误判可下完、实际超期空跑浪费限免。
- `data/config.yaml`：free_window 已从 global 迁到 `site_types[mteam]`。

## 为什么
- 用户指出：free_window 放全局根，加多个平台会被一起当限免——真 bug、作用域错配。
- 迁移垫片：避免带旧配置升级的用户限免设置无声消失。

## 影响的文件 / 范围
- `crates/app/src/config/mod.rs`（SiteTypeConfig +free_window、GlobalConfig -free_window、load_config 迁移垫片 +2 测试）
- `crates/app/src/orchestrator/mod.rs`（scan 取 st.free_window；free_window_fits relax 保留竞争均分）
- `crates/app/src/http.rs`（dashboard 按站点类型算 free_window active/enabled）
- `web/src/lib/types.ts`、`web/src/components/SiteTypesSection.svelte`、`web/src/pages/Global.svelte`、`web/src/pages/Torrents.svelte`
- `data/config.yaml`、`docs/guidelines/selection-algorithm.md` §5.2.1

## 注意事项 / 后续
- 多站点隔离性目前仅单站点 mteam，代码层已 grep 确认无 global.free_window 残留；接入第二站点类型时补一次
  「一站限免一站非限免」集成回归。
- 评审 Minor（下个周期可选）：strictness clamp 上限、前端时区提示、discover_pages(现 6)偏大限频护栏、
  前后端默认值双写、free 关键决策日志偏薄。
- 未来若出现账号级差异需求，可加可选 `AccountConfig.free_window_override`（继承站点默认），当前不必做。

## 规范同步（guideline_changed = true）
- `docs/guidelines/selection-algorithm.md` §5.2.1：free_window 改为**站点类型级**、迁移垫片、relax 保留竞争均分。
