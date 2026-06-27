# feat/mvp 续作草稿（_wip）

> 本文件是 `feat/mvp` 在 changelog 收敛之后继续的工作草稿。按 CLAUDE.md §5：
> 合入 main 时把这些条目折叠进分支正式 changelog，并删除本 _wip 文件。

## 仪表盘增删计数
- audit_log 新增「delete」记录（被动以旧换新 + 主动回收的真删均落审计）；
  ConfigStore 加 `count_kind`；`/api/dashboard` 暴露 `added_total`/`deleted_total`；
  前端「在管种子」卡片下显示「累计 +X 加 · −Y 删」。
