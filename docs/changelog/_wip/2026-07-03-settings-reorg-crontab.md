---
date: 2026-07-03
branch: feat/platform-hardening
type: refactor
scope: config, app, core, web
guideline_changed: true
---

# 设置重整(G1–G4:调度统一/偏好合一/分享率正名/回收汇聚) + crontab 硬约束 + 回收侧 partial 魔力归零

## 做了什么(经两路多智能体作用域评审;用户先审报告定方向:彻底合并 schema、Objective 主入口、先做 G1–G4)

### crontab 硬约束(用户要求:所有定时任务须 cron 驱动可配)
- 一级规范 `docs/guidelines/architecture.md` §6.1 新增硬约束:禁写死间隔,新增周期任务默认接入 cron。
- **改造 4 个历史固定间隔任务为 cron**(各自 spawn 循环把固定 sleep 换成 `cronutil::sleep_dur` 睡到下一触发点,不并入 orchestrator ticker=零风险):
  - `notify summary`(删 `summary_interval_secs` → `NotificationConfig.summary_cron`,默认 `0 0 */6 * * *`)
  - `update` 检测(`UpdateConfig.check_cron`,默认 `0 0 */6 * * *`)
  - `observe` 采样(`ObservationConfig.sample_cron`,默认 `0 0 * * * *`)
  - 账号 profile 刷新(`RefreshConfig.profile_cron`,默认 `0 */5 * * * *`)
- scan/monitor/reclaim 本就 cron;T1/T2/T3 及主页速度统计为高频采样,按用户决定**保留 interval**、仅 UI 正名"采样间隔(非任务调度)"。
- `cronutil::sleep_dur(expr, now, fallback)` 新增。

### G2 偏好合一(优化目标 Objective 作主入口)
- `AccountConfig.objective: Objective`(默认 Balanced,**不从 upload_share 反推**→精确复现旧行为);`Objective::default_upload_share()`(均衡50/最大上行85/最大魔力20)。
- `upload_share: u8` → `Option<u8>`(alias 兼容;None=跟随 objective 份额、Some=显式细调,0/100 仍硬禁);`effective_upload_share()`。
- 手动模式(auto_tune 关)现启用 objective 权重(**新能力**,旧恒 Balanced);auto 模式 objective 只读、κ 接管(自适应链零改)。
- preference 本轮**保留 5 变体、仅 UI/文案正名**为"下载器路由/收种角色"(accepts 拆分属次要正交,留待后续)。

### G3 分享率正名 + 继承
- `target_ratio→hnr_target_ratio`(达标分享率,做种约束)、`min_ratio: f64→paid_min_ratio: Option<f64>`(保护分享率下限,下载消耗保护)——均 serde alias 兼容。
- `SiteTypeConfig.paid_min_ratio_default=1.0` + 账号 Option 覆盖(复用 hnr_* 继承模式)。

### G1/G4 UI + G4 后端零改
- G4 回收:后端作用域本就正确(零 schema 改)。暴露 `prune_out_of_slot_regulars`(DownloaderEditor Toggle);AccountEditor 新建"回收"区(reclaim_cron+保留规则+各下载器回收小结跳转),"调度"区瘦身为"扫描与监控调度"。
- 前端:types.ts 契约同步;AccountEditor 养号偏好重整(objective 三段+配额细调 checkbox);Global.svelte 四处 CronPreset;SiteTypesSection 加 paid_min_ratio_default;SetupWizard/Accounts 字面量更新。

### 回收侧 partial 魔力归零(上轮遗留待办)
- `ManagedView.magic_eligible: bool`(默认 true,serde default);assemble 据 `autopt:partial` 标签置 false;
  `estimate_bonus_rate`/`base_bonus_contribution` 对 !magic_eligible 返回 0 → partial 种回收按零魔力排、不占魔力槽(只靠上行维度计价)。deselect 默认关→当前机队全 magic_eligible=true,零行为变化。

## config.yaml 兼容(全 serde alias/default,零一次性迁移代码——符合硬规矩)
真实 config.yaml(含旧 `target_ratio/min_ratio/upload_share`、无 cron 字段)线上无损读入,账号正常加载。

## 影响的文件
- core:scoring.rs(Objective::default_upload_share + partial 魔力门)、model.rs(magic_eligible)
- app:config/mod.rs(G1/G2/G3 字段+默认+方法+兼容测试)、cronutil.rs(sleep_dur)、notify_manager.rs/update.rs/observe.rs/cache.rs(4 任务改 cron)、orchestrator/mod.rs(caller 改名)、assemble.rs(magic_eligible)、main.rs
- web:types.ts、AccountEditor/DownloaderEditor/SiteTypesSection/NotificationsSection/EventRulesEditor/Global/SetupWizard/Accounts
- 规范:docs/guidelines/architecture.md §6.1(guideline_changed=true)

## 已测/已验证
- cargo 全量:core 120、app 56,零失败零警告(含 3 条新兼容/gating 测试)。
- release 部署健康;真实旧 config serde 兼容无损读入。
- WebUI 浏览器实测(authed):AccountEditor(objective/达标分享率/保护分享率下限/回收区)、DownloaderEditor(prune)、Global(check_cron)全渲染,**零控制台错误**;截图确认布局。

## 规范同步(guideline_changed=true)
- `docs/guidelines/architecture.md` §6.1:所有定时任务一律 crontab 驱动可配(硬约束),记录已合规/待改造清单。

## 第二轮修正(用户反馈)
- **撤销「优化目标 Objective」账号入口**(用户指出它是已淘汰设计):Objective 早已不面向用户,仅作 adaptive.rs 的 κ 插值两极 + auto_tune 关时的 Balanced 回退;auto_tune(默认开)完全接管"上行↔魔力",静态预设与"按下载器自适应"方向相悖。撤回:删 `AccountConfig.objective` 字段 + UI + `Objective::default_upload_share`;`upload_share` 恢复为 `u8`(默认 50)手动配额滑条(auto_tune 开只读)。Objective 枚举保留(adaptive 内部用)。
- **容错**:`upload_share` 加 `deserialize_with`(缺省/显式 null→50),修历史遗留 `upload_share: null`(Objective 临时期存下)导致启动失败;加单测。
- **修 #1**:删「更新」区多余的"更新流量走代理"开关(GitHub 检测无需单独代理开关;network scopes 保留)。
- **修 #2**:多列 grid 里过长 latin 标题换行致同行输入框错位 → 可见标题精简为短中文、字段名移入 hint(SiteTypesSection 4 列 + AccountEditor 分享率行)。
- **G7 记录归类**:logging/observation 统一"记录与观测·"前缀 + 用途文案(诊断 vs 数据分析)。
- **G8 代理就近**:通知渠道类代理开关(telegram/webhook/bark/ntfy/smtp)从 network scopes 移到各渠道卡片就近;network 保留 site/downloader/update 基础设施 scope。
- **G5/G6 核查**:G5 魔力旋钮(force_seed/prune/upload_share)已分层呈现无需新增;G6 继承开关(min_seed_secs/hnr_target_ratio/paid_min_ratio)一致齐全(include_adult 仍用简单 Toggle,既有实现,记录待议)。
- 二次验证:core 120/app 56 全绿;release 部署健康(null 容错后正常启动);浏览器实测 objective 已消失、更新无代理开关、分享率标题对齐、G7 分组可见、零控制台错误。

## 第三轮收尾（无人值守：浏览器核查 + 全面代码审核 + 文档整理 + 剩余待办）
- **修崩溃**：种子页 `each_key_duplicate`——同一种子跨两个下载器时 `TorrentTable` 行 key（仅 info_hash）重复致整页崩。key 改 `account:downloader:info_hash`。
- **修回归（代码审核发现）**：全站限免 `max_add` 放大被基准配额静默压回——新增 `quota_split_total(total,share)`，scan 按**本轮有效** max_add（限免放大值）拆配额。
- **preference→accepts 拆分**：`DownloaderPreference` 收敛 3 变体纯路由 + 新 `Accepts` 收种硬过滤（both/upload_only/bonus_only）；旧值容错反序列化（bonus_only→PreferBonus、upload_only→Balanced）不崩；`config.yaml` 就地迁移把线上 bonus_only 下载器补 `accepts: bonus_only` 保住硬拒收。前端拆两个下拉。
- **include_adult 三态继承**（继承站点默认/自定义），与其它继承字段一致。
- **健壮性**：`parse_site` 排除含 `:` 的子命名空间防碰撞；deadseed 删重复 `#[allow]`、`2*size` 改 f64 防溢出。
- **文档整理**：`docs/` 收敛为**恰好** `changelog/ guidelines/ sites/`。移除 `design-history/`（历史非权威，git 保留）、`reference/`（并入 sites/mteam）。`sites/mteam/`＝`README.md`（API+魔力公式）+`api-empirical.md`（500 样本实证）。`observation.md` 并入 guidelines。交叉引用（CLAUDE.md §0、README、guidelines、代码注释）全部更新。guideline_changed=true（CLAUDE.md §0 + guidelines 结构调整）。
- **观测库注意**：`insert_obs_torrent` 去 upspeed 列，旧 `observations.db` 升级会插入失败——如启用观测请删旧库重建。
- 全面验证：core 120/app 56 全绿；svelte-check 0/0；release 部署健康；种子页崩溃消除、accepts/UI 零控制台错误。详见根目录 `report.md`。

## 第四轮（用户 6 项）
- **#5 限免临近结束控制下载（优先）**：`FreeWindowConsts::remaining_at(now)` 返回距窗口结束秒数；加种带宽门控改为——限免窗口内以**窗口剩余时间**为下完期限且**不放宽**（窗口一结束全站免费即止，尾巴计量），越临近结束越只收下得完的种，自然避免"一股脑开一堆下不完"。窗口外沿用个体 free 剩余。
- **#1 根绝"同一种子挂两遍"**：reclaim 聚合全下载器后新增**跨下载器去重**——同账号同 `info_hash` 多挂=纯浪费空间（魔力账号级、每种只算一次），保留最优一份（受保护>累计上传>做种久）删多余份（H&R 安全，另一份仍做种），封顶 10/轮、dry-run 预览、审计；cutoff 也按 info_hash 去重防重复计数。前端 TorrentTable 行 key 加下载器维度（前一轮已修崩溃）。
- **#2 官方牺牲设计理念**：`should_sacrifice_official` 补详尽注释——极低概率边角事件（冷启动/资源稀缺<50 非官方槽为更大魔力取舍），稳态永不触发、默认常量下几乎不触发系**有意保守**（官方长期价值远高），非死逻辑；官方仍可经末位链删。
- **#4 关文件刷上传 + 硬条件**：`reorder_and_deselect` 已在 qbit-well404（刷上行）启用；新增硬 gate——`accepts=BonusOnly`（仅魔力）下载器**绝不关文件**（魔力种要求全下完）；前端该选项在仅魔力下载器上禁用+警告。
- **#3 站点/全局解耦**：m-team 魔力公式从全局 `selection-algorithm.md` 抽象化、权威公式归 `sites/mteam/README.md §B`（双向链接）；全局文档只留通用契约、m-team 作举例。代码 core 过耦合（rarity/time_factor/official_premium/official_from_name/Discount::parse）审出，记为低优先技术债（多站点前不阻塞）。记忆 [[global-vs-site-decoupling]]。
- **#6 vendor**：`vendor/logroller-0.1.12` 是离线构建时 crates.io 不可达的本地替身（文件日志库），网络恢复后可删。本轮曾被误删、已从 CDN 重新 vendored。
- 验证：core 121/app 56 全绿；svelte-check 0/0；release 部署健康；#4 UI 守卫浏览器实测（仅魔力下载器该选项禁用+警告，零控制台错误）。

## 待办/后续
- preference→accepts 字段级拆分(纯路由 vs 硬收种正交):本轮仅 UI 正名,字段拆分留待后续。
- ReorderAndDeselect 真机实测:默认关,待用户显式在某下载器开启(改真实种文件选择,不擅自开)。
- 稀缺持久性(rarity 时间积分):研究向,需观测数据,续议。
- 账号级 50 槽跨"多账号配置共享同一 m-team 身份":当前单账号已由账号级(跨下载器)cutoff 正确覆盖;多配置同身份为理论边角,记录待议。

## 第五轮（用户 4 项 + 站点解耦）
- **站点专属逻辑解耦（core 站点无关，用户要求"现在做"）**：新增 `crates/core/src/magic.rs::MagicModel`（rarity/time_factor/official_multiplier/regular_slot_cap 参数化，`mteam()`=原标定），scoring/relative_admission 全函数改注入 `&MagicModel`；`official_from_name`+`Discount::parse` 迁到 `site/mteam.rs`；`SiteAdapter` 加 `magic_model()`/`official_from_name()`。行为逐位一致、228 测试全绿、core 无 m-team 硬编码残留。详见 `_wip/2026-07-03-magic-model-injection.md`。
- **限免收尾写进限免自动调整逻辑（非一次性）**：`FreeOverride` 加 `deadline_secs`，`apply_override` 收 `remaining_secs`——临近结束 taper 加种放大 + 设「下完期限」=窗口剩余时间；scan 只消费 `o.deadline_secs`。
- **include_adult / paid_min_ratio 改纯账号级**：删 `SiteTypeConfig.include_adult` 与 `paid_min_ratio_default` 及账号继承；账号字段改 `bool`/`f64`（前端去继承开关、站点类型页去这两控件）。
- **观测实验功能开启**：删旧 `observations.db`（空/旧schema），`observation.enabled=true`，重启建新库。
- 流程：本轮起改用 TaskCreate/TaskUpdate 登记 todolist（此前失职，用户批评，已记 [[must-use-todolist]]）。
- 验证：core 125/app 56/site 15 全绿；svelte-check 0/0；release 部署健康；account-only 设置与站点类型页浏览器实测零控制台错误。

## 第六轮（用户 4 项 + 临期策略重做）
- **临期下载门控重做（原策略过保守致几乎不下载，经多子代理评审）**：废弃"每种独立公平份额 ÷ 竞争人头 × 多个<1 因子连乘"的过悲观模型；改为**全局字节预算**——`已承诺剩余字节(在下 + 本轮已加) + 本种 ≤ 带宽 × 剩余时间 × 0.8`，自限流、不再层层相乘。`dl_limit=0` 时用实测聚合下速估容量。加**轻量 seeder 先验**：大种(>20GiB)且做种人数<5且非新发布→跳过（挑能快下完的）。删死代码 `free_window_fits` 及其测试。
- **临期加严（PAUSE 非 DELETE，评审采纳）**：monitor 每 tick、纯本地数据，对"正在下但明显下不完（剩余/下速 > 窗口剩余×1.5、进度<90%）"的种**停载**（可逆、不丢已下字节、不被 scan 重新加回、sticky 防翻转），腾带宽给下得完的；站点 API 型回收仍守 cron（不每分钟跑，避免 m-team API 风暴）。
- **回收区去重复**：AccountEditor 回收区删掉与下载器区重复的"各下载器回收小结"列表，留一句指引。
- **todolist 纪律入规范**：CLAUDE.md §2.5 明确任务列表工具=TaskCreate/TaskUpdate/TaskList，多需求必登记（[[must-use-todolist]]）。
- **CLAUDE.md 段落统一不换行**（CJK 感知 unwrap，段内单行、结构/代码块/列表保留）。
- 验证：core 122/app 53 全绿；release 部署健康；线上观测**加种恢复**（字节预算放行 13GiB/5GiB 候选、死种检测清 98GiB 卡种），"几乎不下载"已解决。
