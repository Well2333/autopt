---
date: 2026-07-02
branch: feat/platform-hardening
type: feature
scope: core, downloader, app, web
guideline_changed: false
---

# 基于文件可用性的策略:死种放宽(规则D) + 文件级下载优化(rarest-first重排/关高可用文件) + kind持久化

## 做了什么(经多智能体设计评审 + 用户细化,分阶段实施)

### 阶段1:死种规则D「低值闲置」(点①,纯 core)
- `deadseed.rs`:新增 `Verdict::DeadIdleLowAvail` + 常量 `w_idle_secs=4h`/`avail_min_idle=2.0`/`up_eps_bytes=32MiB`;
  `verdict` 加 `uploaded`/`upspeed` 入参;规则D = 未完成 + 加种≥4h + 完整度<2 + 当下零上传 + 累计上传≤32MiB → 删。
  独立于规则C(阈值1=无源,不改),靠完成态/trickle动态豁免/无读数早返回多重防误删。8 条规则D 单测。

### 阶段2:kind 持久化 + parse_site 硬化(基建)
- `model.rs`:新增 `tags::UPLOAD/BONUS/PARTIAL` 常量;`download_one` 加 `kind` 入参,按 CandKind 打 `autopt:up`/`autopt:bonus`。
- **修真 bug**:`parse_site` 原只排除 protected,会把 `autopt:up/bonus/partial/forced/throttled/dlforce` 误判为 site_id;
  改为排除整组保留控制后缀(顺带硬化原 forced/throttled/dlforce 潜在碰撞)。加单测。

### 阶段3:文件级下载优化(点②,qBit only,默认关)
- `file_opt.rs`(新建,纯逻辑,7 单测):`plan_file_priorities(files, params, allow_deselect)`——
  - **所有种**:低可用文件提优先级(<0.5→7/<1.5→6/否则1),rarest-first 加速完成、更平滑(**绝不关文件**)。
  - **allow_deselect(仅上行且无魔力潜力)**:高可用(≥3)且 progress==0 的文件关闭(0);全泛滥则按体积挑到 8GiB 配额提优先级、其余关。
  - 滞回死带(0.2)防 availability 抖动 churn;只回传 diff;不变量:至少保 1 文件在下(防全关卡死)。
- `Downloader` trait 加 `FileEntry` + `files()`/`set_file_priorities()`(默认降级空/no-op,§9);qBit 实现 /torrents/files 读 + /torrents/filePrio 写。
- `DownloaderConfig.file_optimize: bool`(默认 false)+ WebUI DownloaderEditor 开关 + types 同步。
- monitor 挂载(DLFORCE 块后):门 `file_optimize && qBit && 无H&R(min_seed_secs==0) && 未完成 && 非protected && 稳定态`;
  **~T3 频率按 hash 轮转分摊**;`allow_deselect = 带autopt:up && !魔力潜力(官方 或 ≥30GiB)`;有关闭动作→打 `autopt:partial`、`dead_excluded` 全豁免它(不被死种误删)。
- Transmission `size` 由 totalSize 改 **sizeWhenDone**(已选大小),使关文件后容量核算不超算(qBit 的 size 本就是已选,零改动)。

### 战略结论(用户要求讨论:魔力/上行边界)
**保留软边界**:魔力是长期复利主导货币,差距拉大更应向魔力倾斜。**大种/官种即便按刷上行收进,有魔力潜力(官方或≥30GiB)就下满、过渡成魔力种**(只重排不关文件);
只有小/非官/下满也无魔力的上行种才纯 farming(关高可用文件)。

### 阶段4:超容量大包(小盘刷子集)
评审判定高危(依赖 preallocation 关闭、autopt 无法可靠探测,误则爆盘)→ **暂缓未做**,阶段3 稳定后再评估。用户亦已淡化"小盘"框架。

## 影响的文件 / 范围
- core:`deadseed.rs`(规则D)、`file_opt.rs`(新建)、`model.rs`(标签+parse_site)、`lib.rs`
- downloader:`lib.rs`(FileEntry+trait)、`qbittorrent.rs`(files/filePrio)、`transmission.rs`(sizeWhenDone)
- app:`config/mod.rs`(file_optimize)、`orchestrator/mod.rs`(kind 落标签 + 死种入参 + 文件优化挂载 + PARTIAL 豁免)
- web:`DownloaderEditor.svelte`、`lib/types.ts`

## 已测 / 待测
- 已测:cargo 全量测试通过(core 117 含规则D 8+file_opt 7+parse_site 硬化;app 55;无失败);release 构建通过;
  部署 health 200;新加种正确打 `autopt:bonus` kind 标签(线上核实);qBit files() 线上确认返回 per-file availability。
- **待测(§7,file_optimize 默认关,待用户审核后开启验证)**:文件优化端到端(重排/关文件/PARTIAL 打撤/容量缩水/防 churn)需在真实种子上开开关观测;
  规则D 真实误删率需观察(4h 窗 + 四重 AND 硬门,初期保守)。

## 注意事项
- file_optimize 仅 qBit + 无 H&R 站生效,默认关;开启前确认下载器 preallocation 行为(关文件是否占盘)。
- 魔力种绝不关文件(白名单式,kind 缺失/歧义 fail-closed 当魔力种)。

---

## 第二轮(用户细化,经两路多智能体设计评审收敛,2026-07-02)

### 移除 Transmission(评审:删实现、保留 trait §9)
- 删 `crates/downloader/src/transmission.rs` + `pub mod transmission;`;`state.rs` 改**具名弃用分支**(旧配置不崩、明确提示迁移 qBit),`kind` 保持 String(serde 前向兼容)。保留 `Downloader` trait 及 default no-op(未来后端/mock 的降级契约)。
- 理由:TR RPC 无 per-file 可用性(文件优化根本做不了)、无 force-start/set_share_limits/is_unregistered(队列绕过/魔力保活/自动删移除种全失效);且 `set_download_limit` no-op → 付费种被打"已停载"标签却仍全速下载(静默威胁分享率)。0 实例部署。
- 同步:README、`docs/guidelines/architecture.md`、WebUI(DownloaderEditor/SetupWizard 去 TR 选项)、types.ts `DownloaderKind`。

### 文件优化拆成 enum(评审:enum 优于两 bool,消灭非法组合)
- `DownloaderConfig.file_optimize: bool` → `enum FileOptimize { Off, Reorder, ReorderAndDeselect }`(每下载器,`#[serde(default)]`=**Reorder**,即 rarest-first 重排**默认开**;关高可用文件=ReorderAndDeselect,默认不在此档)。
- 重排门放宽:**不再要求 min_seed_secs==0**(重排不关文件、种照常下满,H&R 站也安全);`min_seed_secs==0` 仅约束"关文件"。
- `file_opt.rs`:`mutable` 过滤加 `priority != 0`——**绝不重开已关(prio0)文件**(尊重用户/接管种手动关选 + 对本模块自关文件形成单向 latching,防 cutoff/可用性波动导致反复关开的 churn)。加单测。

### 魔力硬边界:用 50 槽估值替换写死阈值(评审核心纠正)
- **不造新阈值函数**、**不写死 30GiB**:新增 `scoring::magic_retainable(mv, cutoff) = official || slot_bonus_multiplier(mv,cutoff) > FLOOR`,复用既有账号级 50 魔力槽(与准入/回收同源同尺度)。修掉草案里"拿 estimate_bonus_rate(含 time_factor/官方乘子) 与 base cutoff 比"的**量纲 bug**——判定用稳态 `S·rarity`,不因种子年轻而误判无前途。
- monitor 补算账号级 cutoff:仅当有下载器开 ReorderAndDeselect 时,预先跨全下载器组装在管视图 + 非托管做种排名算 cutoff + hash→view 映射;`allow_deselect = deselect档 && min_seed_secs==0 && is_upload && !magic_retainable(view,cutoff)`;拿不到 view → fail-closed 不关。
- **不持久化 uponly 标签、不扩三元 CandKind**(评审:判定每轮可重算、随持仓漂移,持久化=陈旧;三元与 DownloaderPreference::UploadOnly 撞名并破坏二桶配额)。保持"意图(up/bonus 持久)/效果(partial 运行时)/判定(每轮临时)"三轴清爽。
- 冷启动(<50 非官方种,cutoff=0)→ magic_retainable 恒 true → **不关任何文件**(正确特性:槽没满时每个下满的种都吃魔力);SLOT_COLLAPSE_RATIO=0.7 天然构成 fail-closed 安全裕度。

### 关文件冲突处理(评审确认:多数自然消解 + 两处真洞已堵)
- 已核实自然消解:qBit `size`=已选大小(容量核算正确)、`progress` 相对已选计算(部分种照常到 1.0 → 活跃计数/DLFORCE 自然收敛)、`plan_file_priorities` 只关 progress==0 文件(付费<50%规则永不误删)。
- **真洞①**:`autopt:partial` 原豁免**全部**死种规则 → 改为**只豁免可用性类(规则C无源 / 规则D低可用闲置)**,保留 A(零下载)/B(过慢)——防"连已选文件也下不动"的僵尸永久免死。
- **真洞②**:关了文件的种即便 qBit progress=1.0,站点判 0 魔力 → **force-seed 魔力保活排除 autopt:partial 种**(其做种理由是上传非魔力,不该占保活槽)。

## 影响的文件(第二轮增量)
- core:`scoring.rs`(magic_retainable+测)、`file_opt.rs`(不重开 prio0+测)
- downloader:删 `transmission.rs`、`lib.rs`(去 mod + 注释)
- app:`config/mod.rs`(FileOptimize enum)、`main.rs`、`state.rs`(TR 弃用分支)、`orchestrator/mod.rs`(cutoff 预备 + magic_retainable 关文件 + 重排门放宽 + 死种豁免细化 + force-seed 排除 partial)
- web:`DownloaderEditor.svelte`(select)、`SetupWizard.svelte`、`lib/types.ts`
- docs:README、`docs/guidelines/architecture.md`

## 已测(第二轮)
- cargo 全量:core 119(+magic_retainable、+不重开 prio0)、app 55,无失败;release 构建通过。
- 部署 health 正常(:18723 启动完成、已连接 1 账号/2 下载器、死种检测/魔力保活/标签清理运行正常、无 TR 报错)。
- WebUI 浏览器实测(authed):下载器编辑器渲染正常,类型仅 qBittorrent、file_optimize 三档 select 到位、无 Transmission 文本、**零控制台错误**。

## 待办 / 后续(第二轮)
- **回收侧 partial 魔力归零**(评审提及的次要项):reclaim 的 `bonus_value_slotted` 目前对 partial 种仍按满魔力估值(轻度过度保护);partial 种其实产 0 魔力。因 partial 种仍被上行维度正确计价、且 deselect 默认关,列为后续(需给 ManagedView 携带 partial 标志或在装配处处理)。
- **账号级 50 槽跨客户端**、**稀缺持久性(rarity 时间积分)**:评审提出的中期魔力优化方向,记录待议。
- ReorderAndDeselect 端到端实测:默认关,待用户在某下载器开启后真实观测(重排已默认开、纯逻辑已单测)。
