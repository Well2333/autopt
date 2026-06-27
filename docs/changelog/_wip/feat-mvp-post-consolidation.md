# feat/mvp 续作草稿（_wip）

> 本文件是 `feat/mvp` 在 changelog 收敛之后继续的工作草稿。按 CLAUDE.md §5：
> 合入 main 时把这些条目折叠进分支正式 changelog，并删除本 _wip 文件。

## 仪表盘增删计数
- audit_log 新增「delete」记录（被动以旧换新 + 主动回收的真删均落审计）；
  ConfigStore 加 `count_kind`；`/api/dashboard` 暴露 `added_total`/`deleted_total`；
  前端「在管种子」卡片下显示「累计 +X 加 · −Y 删」。

## 选种/回收增强（spec 2026-06-27-downloader-refresh-tiers）— 分阶段
### Phase 2：站点数据内存缓存（魔力计算用，零额外请求）
- cache::SiteInfo + put_site/get_site；扫描搜索结果顺带缓存 tid→seeders/leechers/official；
  reclaim 补全托管种子站点数据，让 bonus_value 算准。
### Phase 6：数据刷新高级设置 UI（全局默认）
- GlobalConfig.refresh 暴露；全局页「数据刷新（高级）」可改 T1/T2/T3/站点/平滑窗/上行饱和阈值（带范围）。

### Phase 4：上行饱和「每下载器·按权重级联」+ 极高价值破例
- 刷上行候选放置时排除「上行已饱和」的下载器（按 weight−fill 在未饱和者中择优）；
  极高价值种(upload_potential≥0.5)破例无视饱和；魔力候选不受影响。
- 被动/突发回收同样限制在未饱和下载器集合（evict_cands/try_*_evict 加 allowed 过滤）。
- 所有下载器都饱和时刷上行候选放弃（级联耗尽）。

### Phase 5：回收双维度双排行（不参与偏好）
- scoring：`upload_value`(上行速率+单位空间累计上传) + `bonus_value`(每GB魔力性价比)；
  `select_reclaim`：按两维度各自排名，`keep_rank=min`，二者皆低者先删，腾够即停；某档归0禁用对应维度。
- reclaim_account 改用 select_reclaim；预览展示「上行/魔力」两值与保留分。

### Phase 3：刷上行/刷魔力 双规则重构（不兼容）
- AccountConfig：`admission_rules`/`objective`/`weights_override` → `upload_rules`+`bonus_rules`+`upload_share`(滑动条配额)。
- 扫描：候选分类(仅匹配上行→上行/仅匹配魔力→魔力/双匹配→魔力/都不匹配→不准入)，各类用各自权重评分；
  `quota_split` 按 upload_share 拆 max_add；上行类受上行饱和约束(极高价值破例)、魔力类受 base_saturated 50 名额约束(官方破例)。
- recommend：一次生成上行+魔力两套模板；http /rules/recommend 返回双规则、去 objective。
- 前端：types/api 改；AccountEditor 优先目标段控→配额滑动条(0/100 端禁用提示)、规则编辑器三标签(刷上行/刷魔力/回收)、applyRecommend 应用双规则、导入导出 JSON 改双规则键。

### Phase 1：分级刷新缓存 + EMA 平滑
- 新增 `cache.rs`：`DlCache`(speed/up_ema/free_space/downloading/full_list + 各级时间戳) + `CacheStore`；
  上行 EMA 平滑（`α=dt/(window+dt)`）。后台轮询 `cache::spawn` 按 T1/T2/T3 频率更新。
- `GlobalConfig.refresh`（T1=10s/T2=60s/T3=300s/site=600s/ema窗=60s/上行饱和=90%，各带范围 clamp）。
- `Downloader::list_downloading`（qBit `filter=downloading` 轻量子集，T1 用）。
- 扫描上行饱和门控改读缓存平滑 EMA + 可配阈值（缓存冷则当次 speed_info 兜底）。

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

## UI/体验七项修复（2026-06-28）
1. **推荐严格度滑条**：`recommend()` 加 `strictness` 0–100，调节门槛（越严格→下载人数要求更高、
   free 窗口更长、体积带更窄、每轮更少 = 质量高数量少）；`AccountConfig.recommend_strictness`(默认50)
   持久化；`/api/rules/recommend?strictness=` 支持覆盖；账号编辑器「养号偏好」加滑条（宽松⟷严格）。
   实测端点：0%→leechers≥1/每轮3；100%→leechers≥5/每轮2。
2. **成人区排查**：`scan_account` 按 mode 输出「{mode} 区搜索返回 N 个候选」日志，便于确认 adult
   区是否有种子返回（mode=adult 取值正确；若返回 0 多为账号站点侧未开放成人区可见，或开关未开）。
3. **通知等级回退默认**：`EventRulesEditor.defaultRule` 用注册表 `default_severity`（取代硬编码 info），
   未配置事件显示其真实默认级别（error→错误/deleted→警告…）；通知区加「↺ 重置为默认」按钮（清空
   events → 全部回退注册表默认开关+级别）。
4. **整体字体调大**：`app.css` `html` 基准字号 16→17px（全站 rem 等比放大）。
5. **站点类型并入全局**：抽出 `SiteTypesSection` 组件并入「全局」页；删除独立 `SiteTypes.svelte`、
   路由 `site-types`、导航项。
6. **全局设置分类折叠+搜索**：新增 `Collapsible` 组件；「全局」按类分组（网络/通知/隧道/数据刷新/站点类型），
   默认折叠、点击展开；顶部搜索框按标题+关键词过滤并自动展开命中类目。
7. **计时器「即将运行」卡死**：调度 ticker 30s→5s（cron 到点后很快刷新 `next`）；仪表盘倒计时归零
   （next 过期）时带 6s 冷却地提前重载，拿到刷新后的下一次时间。

实测：cargo 130 测试通过、clippy 无新增告警；前端 build 0 错；浏览器 5 页 0 JS 错；
字号=17px、搜索过滤+自动展开、站点类型在全局内可编辑、严格度滑条 2 条、通知级别下拉含 warning/error。
