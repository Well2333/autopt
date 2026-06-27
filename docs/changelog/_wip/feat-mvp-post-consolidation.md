# feat/mvp 续作草稿（_wip）

> 本文件是 `feat/mvp` 在 changelog 收敛之后继续的工作草稿。按 CLAUDE.md §5：
> 合入 main 时把这些条目折叠进分支正式 changelog，并删除本 _wip 文件。

## 仪表盘增删计数
- audit_log 新增「delete」记录（被动以旧换新 + 主动回收的真删均落审计）；
  ConfigStore 加 `count_kind`；`/api/dashboard` 暴露 `added_total`/`deleted_total`；
  前端「在管种子」卡片下显示「累计 +X 加 · −Y 删」。

## 成人区下载开关（默认关）
- SiteTypeConfig.include_adult(默认关) + AccountConfig.include_adult(Option,继承)；
  scan_account 开启时额外拉 m-team `mode=adult` 区并合并；前端账号编辑器加「下载成人区」开关。

## free 临近到期未下完：停下载留上传（无需观察列表）
- 加种时给有限期 free 种打 `free_until:<unix>` 标签（`tags::free_until`/`parse_free_until`，
  不用 `autopt:` 前缀以免与 parse_site 冲突）。
- 新增 `monitor_account`，绑定到已有 `monitor_cron`(每分钟)、复用调度 ticker，
  **仅查下载器进度 + 本地推算到期、不拉站点**：已下完→去标签；free 距到期 ≤120s 仍未下完→
  `set_download_limit(hash,≈1)` 停下载、保留上传、去标签，之后按常规种子对待。
- `Downloader::set_download_limit`（qBit `setDownloadLimit` / Transmission `torrent-set`）。
- 实测：给一个已完成 autopt 种子打 `free_until:1`，监控 ~10s 内自动去标签；
  qBit 每种 setDownloadLimit 设 1/复位 0 均生效。
