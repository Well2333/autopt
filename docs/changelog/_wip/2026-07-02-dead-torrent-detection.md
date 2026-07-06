---
date: 2026-07-02
branch: feat/platform-hardening
type: feature
scope: core/deadseed, downloader, orchestrator, state
guideline_changed: false
---

# 死种检测:加种后下不动(零下载/滞涨/无完整源)自动删除 + 选种预筛(经多智能体设计评审)

## 做了什么(用户需求:下不动的冷门大包白占容量,须监控并删)
- 新增纯逻辑 `crates/core/src/deadseed.rs`(可单测,11 用例):
  - `verdict(size, downloaded, progress, time_active, dlspeed, state, fair_bps, swarm, mark, cfg) -> Verdict`,三条死因:
    - **规则A 零下载**:活跃下载 ≥2h 仍零下载(≤32MiB)→ DeadZero。免持久化、与体积无关、最安全。
    （2026-07-02 由 6h 收紧为 2h。）
    - **规则B 滞涨**:活跃 ≥2h 且窗口内进度增量 < ALPHA(0.15)×min(1, 公平份额速度×2h/体积)→ DeadSlow。
      （2026-07-02 收紧:窗口 6h→2h、ALPHA 0.05→0.15，即要求最低下载速率由公平份额 5%→15%。）
      公平份额速度 = 下载限速/(在下数+1)(复刻 free_window_fits 均分)。自动区分超大种(300GB 合理慢不误删)与小种(几GB 还不动=死)。
    - **规则C 无完整源**(用户补充:tracker 汇报的完整度+最后可见时间):seeders(num_complete)==0 且完整度(availability)<1
      且最后见完整副本 ≥1h(或从未见且活跃≥1h)→ DeadNoSource。最快最准(~1h)。
  - `undownloadable_on_search(seeders, age, cfg)`:选种预筛,seeders==0 且过新种宽限 → 判不可下。
- **计时用活跃下载秒数 time_active**(排除被暂停/限速时段、下载器侧持久值 → 重启安全),绝不用墙钟。
- DlTorrent 补字段:added_on/dlspeed/time_active/downloaded/availability/seen_complete;qBit 与 Transmission map_torrent 解析
  (qBit /torrents/info 零额外请求;Transmission fields 数组追加 addedDate/rateDownload/secondsDownloading/downloadedEver;
  Transmission 无 availability/seen_complete → 规则C 对其不生效,交规则A/B)。
- monitor_account 插入死种块(在停载/限速决策之后、下载队列绕过之前):
  - **硬排除门**:progress<1 且 uploaded==0(有产出即保留)且 非(need_pause/paid_resume/throttled/free_expired/PROTECTED)
    且 state∉{queuedDL/checkingDL/checkingUP/checkingResumeData/moving/allocating/pausedDL/stoppedDL}。
  - **下载器健康门 dl_healthy**:本下载器当前有下载速率才判死,防我方网络/下载器故障致全体零速时误删。
  - 命中 Dead → client.delete(hash, true) 释放空间,复用 MAX_AUTO_DELETE_PER_CYCLE=5 封顶 + audit + notify(TorrentDeleted)。
  - 滞涨锚点存 `state.dead_watch`(内存 HashMap,键 account:dl:hash);推进充分则复位重新计窗;每轮清理已不存在的种防泄漏。
- scan_account 选种预筛:seeders==0(集群无完整源)的 m-team 候选跳过不加(仅对可信 seeders 站点启用;m-team lastSeederAction
  实测大量为 null 不可靠,故只用 seeders);记 dead_skipped 日志。

## 为什么
- 用户:自动下的冷门大包无源/极慢、根本下不动,白占容量、不产上传不产魔力,须监控并直接删;筛选时能识别的死种不加。
- 全自动托管下用户不关心下载内容,死种因"占坑不产出"才删——判定只看能否下得动/是否产出,绝不看类别(见 [[no-content-category-fussing]])。

## 修正(2026-07-02,用户反馈)
- **计时改用种子加种时刻 `added_on`(下载器持久值),age_secs=now−added_on**;**删除内存锚点 `dead_watch`**、
  规则B 改为「加种以来平均下载速率 < ALPHA×公平份额」。**重启后照样能算龄识别死种**,不再从内存零重等。实测:重启后立即
  删除一个重启前加的种(日志"加种 4.7h")。
- **未完成种的 uploaded>0 不再作保留理由**:未下完=站点看来 0 魔力、毫无意义,魔力种不追求上传,途中零星上传无意义。
- **"正在推进"豁免阈值改为动态** `max(2×体积/24h, 128KiB/s)`(须达约 12h 下完本种的速率才算真在推进),
  避免超大种以龟速"假装在下"却永远下不完、逃过删除。小种(≲5.5GB)用 128KiB/s 地板。
- 阈值收紧:规则A 零下载 6h→2h;规则B 窗口 6h→2h、最低速率要求 公平份额 5%→15%。

## 影响的文件 / 范围
- `crates/core/src/deadseed.rs`(新建)、`crates/core/src/lib.rs`(注册)
- `crates/downloader/src/lib.rs`(DlTorrent +6 字段)、`qbittorrent.rs`/`transmission.rs`(解析)
- `crates/app/src/state.rs`(dead_watch)、`crates/app/src/orchestrator/mod.rs`(monitor 死种块 + scan 预筛)

## 注意事项 / 后续(待测/已测)
- 已测:cargo test 全量通过(core 110 含 11 死种;workspace 无回归);release 离线构建通过;真机部署 health 200。
- 待观察(真实环境):死种删除需满足宽限(无源 1h / 零下载 6h / 滞涨 6h),部署后需观察数小时确认①正确删掉卡死大包
  ②绝不误删合理慢的活种(核心)。选种预筛 seeders==0 跳过应即时可见于扫描日志。
- 保守化护栏:uploaded==0 才判死、dl_healthy 健康门、瞬时下速≥128KiB/s 豁免、metaDL/排队/校验豁免、time_active 计时防限速误累、
  删除封顶 5/轮、ALPHA 给合理慢大种留 20x 余量。宁漏删不误删。
- 常量(W=6h/ALPHA=0.05/无源宽限1h/TRICKLE=128KiB/s 等)集中在 deadseed.rs DeadParams;如需按机队调可后续外置 config。
- 遗留:重启清空 dead_watch → 滞涨种多等一个 6h 窗口(偏保守);批量删死种通知未节流。
