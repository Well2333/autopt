---
date: 2026-06-29
branch: feat/platform-hardening
type: feature
scope: app(config/http/state/orchestrator/downloader) + web(wizard/store/account) + docs + guidelines
guideline_changed: true
---

# 选种策略滚动替换 + 向导/凭据/观测 + freeuntil标签清理 + 模拟运行弹窗 + 移除迁移代码

## 追加（2026-06-29 第十一轮，本会话）— 魔力保活:强制做种高魔力低上传种(N 可配)

用户:高魔力但低上传的种易被下载器排队停做种、丢魔力 → 为最高效的 N 个(可配)设强制继续(绕过队列)、并压低单种资源占用。多 subagent 验证 qBit API 后实现:
- **qBit 无每种连接数限制**(仅全局)→ 资源占用用「单种上传限速 + N 数量本身」控制(force_seed_upload_limit_bps)。
- 新增 Downloader trait: `set_force_start`/`set_upload_limit`/`set_share_limits`(默认 no-op,Transmission 自动跳过);qBit 实现
  `/torrents/setForceStart`、`/setUploadLimit`、`/setShareLimits`(force 时 ratio/做种时长设 -1 防被分享限制停种)。
- 选种(纯逻辑 `scoring::select_force_seed`):在**已完成+autopt托管+低上传(upspeed=0)** 的种里,按**绝对魔力** `estimate_bonus_rate`
  降序取前 N(槽位按种子计,故用绝对魔力非每GB;大/冷/官方天然最高)。
- 集成 `monitor_account`(每分钟):算 desired 集 vs 现有 `autopt:forced` 标签集,差量 force/解除,幂等、仅变更时打日志;
  N=0/掉出前N → 自动解除(set_force_start false + 恢复全局分享限制 + 解除限速 + 去标签)。
- 配置 per-下载器 `force_seed_top_n`(默认0) + `force_seed_upload_limit_bps`;WebUI 下载器编辑器「魔力保活(强制做种)」区:N + 单种上传限速(KiB/s)。
- 仅作用于已完成种、绝不启动下载 → 与 paid-pause/free 监控/回收互不冲突。4 个纯逻辑单测(取前N/排除活跃上传/官方冷门优先/N=0与超量)。

## 追加（2026-06-29 第十轮，本会话）— 修复检索:用 discount=FREE 过滤检索免费种（成人区漏种根因）

用户指出成人区有大量免费种却没被选。诊断(接口取样)证实:**免费种不在「最新/最大」排序里**——成人区最新 300 全是
50%off/normal(0 免费),但 m-team 搜索支持 `discount:"FREE"` 过滤,成人区免费种 **total=1612**(中位 115GiB)。
旧检索只按 CREATED_DATE/SIZE 排序 → 完全检索不到这些免费种。
- **修复**:`SearchQuery` 加 `discount` 字段;`mteam.rs` 按其加 `discount` 入 body;`search_plans` 每轮每区新增两条
  **免费过滤** pass(免费·最大 + 免费·最新),与原最新/最大合并去重。
- 实测:成人区候选 200→**384**(补回免费种)、综合区 200→331;dry-run 选中 MWeb 官方免费种。
- 注:成人区免费种**多为非官方**(team None;用户所说"免费官方"略有出入),但免费=零下载量,本就是默认抓取对象,现已纳入排行竞争。
- 第七~九轮的 free_window/recommend 文案回滚至详细版（用户要求）。

## 追加（2026-06-29 第九轮，本会话）— 清理 WebUI 文案里的内部实现/设计细节

用户要求:面向用户的 WebUI 不得暴露内部实现/设计机制。逐处审核并改写为「只讲做什么、不讲怎么实现」:
- AccountEditor:「规则改动自动保存（约 5s 合并提交）；上传带宽自动读自下载器全局上传限速」→「改动会自动保存」;
  自动调节文案去掉内部标量 `κ=0.46`→「养号成熟度 46%」;「自动重生成规则」→「自动生效」;手动文案去掉「评分策略」。
- recommend 生成说明(recNote)去掉「组合反馈式动态准入/挤进做种前 50/分位/竞争≤N×/体积≤X」等内部机制,改为用户向描述。
- Global·全站限免:去掉「搜索发现/多翻几页/偏向魔力评分/放宽准入/下载带宽门控」等机制词,改为「更积极抓取大/冷/官方高价值种」。
- Global·数据刷新:去掉「EMA」算法名(留「平滑时间窗」)。
- DownloaderEditor:去掉「估算 free 时间/判断上传链路/门控不生效/双维度自动选最低」等机制,改为「设好全局限速调度更好」「自动删价值最低的种」。
- SetupWizard:移除已删除的「应用推荐」按钮指引 + 「准入规则」;站点类型 EmptyState「由后端」→「由系统」。
- 保留:操作性实时日志 / 模拟运行测试的详细决策日志(用户明确要详细诊断信息,属诊断而非设计文案)。
- 浏览器实测:κ=/5s 合并提交/读自下载器/EMA/门控/组合反馈 等术语在渲染文案中均已消失。

## 追加（2026-06-29 第八轮，本会话）— 非免费下载改 opt-in + 最低分享率保护

用户要求:任何增加下载量的行为不得默认;非免费下载需账号显式开启+设最低分享率;跌破即暂停所有非免费下载;成人区不要专门配额、只需综合+成人合并排行择优(已是此行为)。
- **账号字段** `allow_paid_download`(默认 false) + `min_ratio`(默认 0)。**默认只下免费种**(零下载量)。
- **准入门控**(`scan_account`):每轮取 profile 分享率(存 `AppState.account_ratio` 供 monitor 用);
  `paid_ok = allow_paid_download && (min_ratio<=0 || 当前分享率>=min_ratio)`;`paid_ok` 为假时**非免费候选全挡掉**(只收免费)。分享率未知时保守按不达标处理。
- **跌破即暂停**(`monitor_account`,每分钟):加种时给非免费种打 `autopt:paid` 标签;若当前分享率<min_ratio,
  暂停所有 `autopt:paid` 且未下完的种(限速≈0、保留上传);下完则去该标签。
- **第七轮的「非免费官种默认下载」改为受此门控**——即默认不再下载非免费官种,需用户开 `allow_paid_download`+设 `min_ratio` 才下。
- **WebUI**:账号编辑器新增「非免费下载」区:开关(danger)+ 最低分享率输入(开启时提示必设);默认关。
- 成人区:确认无需配额——综合区+成人区候选已合并去重、统一按价值排行择优(merge+rank)。
- 实测(dry-run 三态):默认 paid off→非免费被挡;paid on+分享率达标→放行(+1 非免费);paid on+min_ratio=999(跌破)→
  非免费被挡且打「只收免费」日志。还原默认。

## 追加（2026-06-29 第七轮，本会话）— 修复官方种识别 + 非免费官种准入（漏官种/成人区根因）

用户多次反映漏掉大量官方种 + 成人区被忽略。诊断（一次性 m-team 接口取样核实）找到两个真 bug：
- **官方种识别完全失效**：原 `mteam.rs` 判 `status.pickType=="official"`，但实测 m-team 的 pickType 只有
  `normal`/`hot`，**官方种 pickType 也是 "normal"**！正确信号是发布组 **`team`**——实测 MTeam=team9、MWeb=team44。
  修复：`official = team∈{9,44} || 名称含 -MTeam/-MWeb || (旧 pickType/标签兜底)`。此前 `official` 恒 false →
  官方种从未享 S^1.5 无上限加成、从未破 50 上限、评分被严重低估。
- **is_free 硬门挡掉非免费官种/成人区官种**：`recommend.rs` 的魔力规则要求 `is_free==true`，而官方种多为
  非免费（用户例 874802=PERCENT_50）。修复：魔力规则改两条（任一命中）——①免费种 ②**官方种(无 50 上限·可非免费)**：
  `official==true && size<=cap`，不要求免费（官方魔力一次下载永久产出、值得为其花下载量；非官方非免费仍不收，保持「合理」）。
- 已对现有账号**重新生成规则**（含新「官方种」规则）。实测 dry-run：命中 1-2 → **35**，Top 选中全是 MTeam 官方大种
  （评分 8.29，含 SIZE 发现挖出的 2015 老官种）。
- 单测：`mteam::official_detected_by_team_id`、`recommend::official_non_free_admitted_but_plain_non_free_not`。
- **成人区说明**：is_free/识别 bug 修复后成人区 200 候选已公平参与竞争；但成人官种多为小体积旧 JAV（~1-5GB），
  按 m-team 魔力公式(大种高效 S^1.5)价值远低于 60-90GB 普通官方 UHD，故按价值排序常被挤后——属正确经济学、非排斥。
  如需「保证成人区配额」可另加 per-zone 额度（待用户定夺，会牺牲部分魔力效率）。

## 追加（2026-06-29 第六轮，本会话）— 全站限免改用户自定时间 + 搜索算法优化（核心）

用户定调：全站 free **无需程序自动判断**，由用户自填时间；重点是**优化搜索算法、更好地找到合适种子**。
- **搜索发现多策略（核心改进）**：原来每轮只搜「最新 100」(CREATED_DATE DESC)，漏掉非新的大/冷/官方高魔力种。
  改为多 pass 发现：**始终**「最新 + 按体积降序(SIZE DESC)首页」；free 窗口再多翻 `discover_pages` 页大种 + 一页最冷门(SEEDERS ASC)。
  多 pass 结果**按 tid 去重**合并喂给既有准入/评分。发现 pass best-effort（站点不支持该排序则跳过、降级到仅最新）。
  实测：normal/adult 区候选 **100→200**（最新 100 + 体积最大 100，零重叠），SIZE 排序 m-team 支持、生效。
- **free 窗口改「用户自定时间」**：废除占比启发式自动检测，改 `FreeWindowConsts{enabled, windows:[{start,end}], ...}`，
  `active_at(now)=enabled且now落入任一窗`（零误判、零额外 API）。保留 `apply_override`（偏魔力·放宽·加额·放宽下载门控）。
- **WebUI**：全局设置新增「全站限免窗口」分类——开关 + 多个免费时段(datetime-local 选时间)增删 + 「生效中」实时标记 + 误设警告。
  dashboard 暴露 `free_window.active`（由时间窗+now 全局算）。
- 纯逻辑单测：时间窗 active_at（边界/多窗/禁用/夹紧非法窗）、search_plans（非free仅2pass / free扩展）、apply_override。
- 移除上一轮的占比检测代码（detect/free_fraction/FreeWindowState/per-account snapshot）。

## ~~追加（2026-06-29 第五轮）— 全站限免自动检测地基~~（已被第六轮「用户自定时间」取代）

m-team 等站点不定时开「全站限时免费」（全站下载皆 free），此时应抢高魔力价值种（大/冷/官方）。多智能体研讨后搭好地基（默认关，落地测试待真实 free 窗口由用户触发）：
- **检测**（纯逻辑 `crates/core/src/free_window.rs`）：复用每轮扫描已有候选的 `is_free` 占比，**零额外 m-team API**；带滞回（enter 0.90 / exit 0.60）+ 持续确认（≥2 轮）+ 样本下限（≥30）+ 硬时限（6h 强制退出）。**`enabled` 默认 false**（误判会花真实下载量、伤分享率，代价高）。
- **策略覆盖** `apply_override`：窗口生效时在自适应 κ 产出之上叠加——权重向魔力拉拢(`bonus_pull` 0.6)、放宽严格度(×0.5,下限10)、配额让给魔力(`share_cap` 25)、加大每轮抓取(`add_mult` 2×,封顶20)、放宽 free 下载带宽门控(`free_window_fits(relax=true)`:满速独占能下完即收)。不改 κ 本身、不动 H&R/保留/容量上限/删种封顶。
- **运行态可观测**：`AppState.free_window_state` 每账号快照（active/free 占比/样本/起始），`/api/dashboard` 暴露；进入/退出打边沿日志。实测 dashboard 显示当前 free 占比 27%(常态基线)、active=false。
- 配置 `global.free_window`（serde 默认+`clamped()`，全部常量在线可改，**留待真实窗口期联调**）。12 个纯逻辑单测（滞回/阈值/低样本/硬时限/夹紧/覆盖偏置）。
- **落地测试计划**（真实 free 窗口，用户触发）：设 `free_window.enabled=true` → 看 dashboard active 翻 true → 先 dry-run 预览将抢哪些 → 观察加种偏大/冷/官方、磁盘不超 cap、下载量只花在真 free 种 → 据观察调常量。误判即刻 `enabled=false` 回滚。

## 追加（2026-06-29 第四轮，本会话）— 自适应「自动换挡」可视化 + 账号级开关

用户要求：自适应应像「自动换挡的汽车」（能看见换挡），而非黑盒「自动挡」。即调节要**直观回显到两条滑条**，并单独加开关。
- **账号级 `auto_tune` 开关**（config `AccountConfig.auto_tune`，默认开）：取代纯全局开关；orchestrator 改 `adaptive.enabled && acct.auto_tune` 才走自适应，关闭则清快照、退回静态。
- **实时档位回显**：AppState 存每账号 `AdaptiveSnapshot{kappa,upload_share,strictness,up_util}`，`/api/dashboard` 暴露；AccountEditor 开启自动调节时每 10s 轮询 dashboard，把**当前生效的严格度/上行配额实时显示到两条滑条**（κ 漂移时滑条自己动=可见换挡）。
- **交互**（照用户截图）：养号偏好右上加 `自动调节` Toggle + `?` 问号(title 悬浮说明)；开启→两滑条 `disabled`(置灰只读)、`应用推荐`置灰；关闭→恢复手动拖动+应用。文案随状态切换（「⚡ 自动调节中 κ=.. 上行利用率..%」）。
- 验证：svelte-check 0 err；浏览器实测 开→2滑条+应用全 disabled、显示 κ；关→2滑条+应用全 enabled；切换持久化到 config 且不串改其他字段。

## 追加（2026-06-29 第三轮，本会话）

- **养号偏好「浮动自适应」权重（多智能体研究 + 红队风险评审后落地）**：废除死权重。新增纯逻辑
  `crates/core/src/adaptive.rs`——单一成熟度标量 **κ∈[0,1]** 随运行信号连续驱动 权重(上行↔魔力)·准入严格度·上行/魔力配额。
  - 信号：上行链路利用率(平滑 EMA/饱和阈，主导) + 做种槽位填充(/50) + 最久做种时长(/7d 慢通道，封顶 0.7)。
  - κ≈0 冷启动/上行没跑满 → MaxUpload 权重 + 放宽严格度(×0.2) + 上行配额 85%；κ≈1 上行稳定/养久 → MaxBonus + 严格度=用户值 + 上行配额 35%。全程线性插值。
  - 防抖/护栏：κ 再做一层 EMA(α=0.3) 抗极限环；有效严格度只在 [15,用户值] 浮动；新增**每轮滚动替换(真删)上限** `evict_cap=max(6,max_add×2)`，避免一次性大批删种。
  - 集成：`scoring::lerp_weights`；scan_account 每轮采集信号→`adaptive::effective`→喂既有 candidate_score 权重 / RelParams 严格度 / quota_split_with 配额（不改评分/准入引擎）；AppState 存账号级 κ。config `global.adaptive`(serde 默认即启用)。
  - 可观测：每轮日志 `自适应 κ=.. (上行利用率 .. · 做种 ../50 · 最久做种 ..d) → 权重../严格度../配额..`，dry-run 弹窗可见。
  - 实测：κ=0.45（上行 23–28% 欠载）→ 上行优先权重+放宽+上行配额 63%（上行3/魔力2），κ 随利用率漂移平滑不跳变；删种逐轮 1–3 个、无突发。8 个纯逻辑单测(单调/夹紧/EMA限幅/冷启动/稳态收敛等)。
- **标签清理推广到全部 autopt 命名空间孤儿**（不止 free_until）：`tags::is_autopt_owned`（autopt/autopt:*/tid:*/free_until:*）；monitor 每分钟清理全局标签表里未被任何种子使用的 autopt 标签（**绝不碰用户自建标签**）。实测一次清理 136 个 tid:*/free_until 死标签。

## 追加（2026-06-29 第二轮，本会话）

- **选种/加种策略重构（核心）**：解除「m-team 50 做种位」对加种的硬门控（原
  `orchestrator/mod.rs:364` 直接 `continue`），改为只折扣评分（`SATURATED_BASE_FACTOR`）；
  准入改「**上行优先**」——候选只要作为刷上行能准入即按上行收，下载不再被魔力 50 槽准入卡死。
  配合既有「被动以旧换新」(`plan_placement`/`value_per_gb` 按实时上传速度+闲置惩罚选 victim)，
  实现**滚动替换**：容量满时删已满足 H&R 的低速/低价值种、换入更优新种（真实删除，受 HnR 守卫+保留规则保护）。
  实测：重启后新种开始加入、低价值种被换出（一次性清理历史死种 ~35 个后收敛，非持续 churn）。
- **freeuntil 标签生命周期清理**：种子下完/删除后，monitor 每分钟清理 qBit 全局标签表里残留的孤儿
  `free_until:*` 定义（`Downloader::list_tags`/`delete_tags` 默认空实现，Transmission 自动跳过）；
  实测清理 66 个历史残留标签。
- **模拟运行测试改弹窗**：账号级「🧪 模拟运行测试」由原来只弹 toast 改为**弹窗展示完整决策日志**
  （搜索→准入→选种→加种/换出/跳过及原因）。新增 `Orchestrator::scan_account_dry`（订阅事件流跑 dry-run
  并按账号抽取日志，不改 `scan_account` 本体）；`/api/scan/run` 返回 `report`；前端复用 `Modal.svelte`。
- **移除一次性迁移代码**：删 `migrate_db_to_yaml`/`migrate_plaintext_secrets` 及辅助
  (`remove_master_key`/`has_enc_fields`/`decrypt_enc_in_place`) 与 `config/crypto.rs` 整模块、相关测试、
  `sqlx`/`FromStr` 导入；main.rs 启动不再跑迁移（软件未发布、只管本机，迁移已一次性完成）。
- **WebUI 鉴权核验（结论）**：敏感数据回传**安全**（仅 `has_*`，实测零泄漏）；但**无任何鉴权**且默认绑
  `0.0.0.0:18723`——局域网/同机可无凭据全控。已记录，待用户定（建议默认绑 127.0.0.1 或加 token 鉴权）。
- **规范同步**：CLAUDE.md 顶部加「会话级硬性·不可遗忘」强提示块（强化 §2 自驱、新会话必重读守则）。
- 文档：README 修正「默认回收 dry-run」不实表述（实为 HnR 守卫下真实滚动替换，模拟运行测试用于预览）。

## 原始（第一轮）：向导加载修复 + 凭据改明文(移除 master.key) + 本地观测文档

## 做了什么
- **设置向导**：修复「配置加载中…」永久卡住 + 新用户未自动弹窗。根因是
  `configStore.loading` 初值 `true`，使 `App.svelte` 的引导守卫 `!loading` 永不调用 `load()`
  （默认仪表盘页不碰 configStore）。新增 `ConfigStore.ensureLoaded()`（含在途去重），
  `App.svelte` 改为无条件引导加载；浏览器实测：无账号自动弹向导且正常显示内容。
- **凭据改明文、移除加密**：删除运行期 AES-GCM 加密与 `master.key` 生成。
  - 磁盘字段改名：`api_key_enc→api_key`、`password_enc→password`、`named_token_enc→named_token`、
    通知渠道 `settings.<x>_enc→<x>`，均明文存 `config.yaml`。
  - `AppState` 去掉 `crypto`；`http.rs` 的 redact/process 改为明文合并（仍只回显 `has_*`、绝不外泄明文）。
  - 新增一次性迁移 `migrate_plaintext_secrets`：用既有 `master.key`/`AUTOPT_SECRET` 把历史
    `*_enc` 解密为明文并删除 `master.key`（幂等）。`migrate_db_to_yaml` 改为无类型原样转写以保留 `*_enc`。
  - `crypto.rs` 降级为「仅迁移用只读解密」（不再加密/不再生成密钥）。
- **本地观测**：新增面向用户文档 `docs/observation.md`（功能/记录字段/隐私/AI 分析提示词模板），
  并加强向导与「全局·实验功能」文案 + 文档链接。
- 文档同步：README 移除 `master.key`/`AUTOPT_SECRET`、改述凭据为明文存储。
- 日志文件名 `YYYY-MM-DD.log`：logroller 现做不到（只能 `name.date`），已向上游提 issue
  （alasdairpan/logroller#19），本地暂不改。

## 为什么
- 向导对新用户是第一入口，卡死=不可用。
- DB 已非必然存在、凭据无加密必要；明文 + 数据目录权限更简单透明，且彻底去掉 `master.key` 困惑。

## 影响的文件 / 范围
- web: `App.svelte`、`lib/config.svelte.ts`、`components/SetupWizard.svelte`、`pages/Global.svelte`
- app: `config/mod.rs`、`config/crypto.rs`、`http.rs`、`state.rs`、`main.rs`、`telegram.rs`、`orchestrator/mod.rs`(test)
- docs: 新增 `docs/observation.md`；更新 `README.md`

## 注意事项 / 后续
- 升级既有部署：启动自动迁移加密→明文并删 `master.key`；缺密钥且仍有 `*_enc` 时会报错中止（不破坏数据）。
- 已在真实 data/ 上验证：迁移成功、mteam 账号连接正常、master.key 已删、`config.yaml` 0 个 `_enc`、API 仅回显 `has_*`。
- 验证：`cargo test -p autopt` 53 passed；`svelte-check` 0 errors。

## 追加(2026-06-30)：观测范围收敛 — 验证完的不再采、其余优化
- **背景**：首批 ~21h 单账号观测数据离线复盘，证实核心假设：魔力随时间**线性累积**(增速≈37/h、
  变异系数 0.17)、中途回收 ~19 个低值种后增速不变(淘汰不伤魔力)。结论既已成立 → 不应再让所有人重复采集。
- **移除账号级 `obs_account` 表**及其采样：删 `insert_obs_account`、`count_obs` 只数 obs_torrent、
  采样循环去掉 `site.profile()`(**顺带省掉每小时一次站点 profile 调用**，对 m-team 零额外请求)、
  `SampleTarget` 去掉站点适配器。
- **优化 `obs_torrent`**：移除瞬时 `upspeed` 字段(单点噪声、信息量低；吞吐看 uploaded 增量)。
  逐种观测重新定位为「**上传需求(字节产出)预测**」——逐种魔力无法从账号级数据归属,这是仍未验证、
  仍值得积累的方向。
- 文档同步：`docs/observation.md`(删 obs_account 表/profile 描述/upspeed、加范围收敛说明)、
  `obs.rs`/`observe.rs` 模块注释。观测仍**默认关闭**。
- 关联清理：删除遗留 `data/autopt.db`(已废弃、app 不再打开)，其内首批观测数据先抽取为无密钥 CSV
  (`data/obs_legacy_2026-06-28_*.csv`)留存；修正 `tuning.rs` 过时注释(autopt.db→config.yaml)。
- 验证：`cargo test --workspace` 179 passed；`cargo build` 干净。观测当前禁用→运行中二进制无需立即重部署
  (下次开启观测前重建即可)。
