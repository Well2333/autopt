---
date: 2026-07-02
branch: feat/platform-hardening
type: refactor
scope: core, app, downloader
guideline_changed: false
---

# 移除"一次性迁移/清理逻辑常驻代码"的冗余 + tid 改从 properties.comment 解析(不再靠 tid: 标签)

## 背景/教训
上一步我把「清理旧标签」这种**一次性数据迁移**写成了监控循环里**每分钟永久执行**的代码——错误。
一次性数据操作应**用脚本跑一次就完**,绝不写进常驻代码路径。据此全局审计并移除同类冗余。

## 移除的冗余代码
- **监控里的废弃标签清理块**(orchestrator monitor):每轮遍历删 src:/free_until:/paid/tid: —— 删除。
  连同 core 的 `tags::obsolete_tags()` 助手 + 其单测一并删。
- **`migrate_legacy_free_window`**(config `load_config`):把旧 `global.free_window` 迁到 `site_types[]` 的一次性迁移,
  却写在**每次加载配置都跑**的路径里;且那个"旧格式"只在本未发布分支里短暂存在过(我自己改的),现配置早已是新格式。
  删除该函数 + 调用 + LegacyRoot/LegacyGlobal 结构 + 2 个迁移单测。
- **dlrate 热路径里的死遗留**:换档过滤器中 `free_until:`/`autopt:paid` 清理子句、`cur_dlrate` 的 `parse_free_until` 兜底
  —— 这两类标签已不再写入且已从所有种清空,子句是死代码,删除。
- **`tags::PAID` 常量**:付费判定早已改由 `dlrate_*` 派生,PAID 标签无任何生产引用,删除。

## tid 改从 properties.comment 解析(替代"单加 tid: 标签")
- 根因:qBit v4.6.4 `/torrents/info` **不返回 comment**(为空),但 `/torrents/properties` 的 comment **含 m-team tid**。
  过去因 info.comment 为空,只能靠遗留的 `tid:` 标签(几百个,污染下载器标签表)。
- 修复:`QbitClient` 加 hash→comment 懒缓存;`list()` 对 comment 为空的**托管种**从 `/torrents/properties` 补取 comment(含 tid)
  并缓存(comment 静态,只取一次;每轮至多补 80 个,重启后 lazy 重建),`resolve_tid` 照常用 comment。
- 随后**一次性脚本**删光全部 `tid:` 标签(a60 115 + well404 1 = 116 个;deleteTags 全量移除+删定义),不写进代码。

## 一次性清理(脚本执行,非代码)
直连 qBit deleteTags,两下载器:src:/free_until:/paid(此前已被那段错误的常驻代码清空,验证为 0)+ tid:(116 个)。
清理后两下载器仅剩当前在用标签(autopt / autopt:acct:mteam / autopt:dlforce / autopt:forced / autopt:mteam / dlrate_*)。

## 审计保留(非一次性迁移,属持续性兼容,故保留)
- `resolve_tid` 的 `tid:` 兜底 / `parse_tid`:tid 现主要来自 comment,tid: 兜底为防御性(现已无 tid: 标签,恒不命中),低风险保留。
- scoring `cutoff=0 向后兼容`、serde 默认补齐缺字段、`keep_secret`(配置 PUT 保密)、老种 `age=0→成熟`:均为默认值语义/持续兼容,非迁移代码。

## 已知遗留(独立问题,未在本次修,观测默认关故休眠)
- `observe.rs` 仍读**已退役的 `free_until` 标签**(现恒返回 0)。观测子系统重启用时应改读 `dlrate_*`。已记录待办。

## 验证
- cargo 全量测试通过;release 构建通过;部署 health 200。
- 删 116 个 tid: 标签前后 dashboard 计数完全一致(托管 366/官方 322/非官方 44)→ 证明 tid 已能从 comment 正常解析。
- 两下载器废弃标签定义均归零。
