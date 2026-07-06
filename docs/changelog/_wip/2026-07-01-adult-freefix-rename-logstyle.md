---
date: 2026-07-01
branch: feat/platform-hardening
type: fix
scope: core/model, app/logging, config
guideline_changed: false
---

# 修复「成人区种子长期下不下来」根因(无限期免费被判 0 秒) + 下载器改名 + 日志改 YYYY-MM-DD.log

## 做了什么

### 1)成人区下不下来——根因修复(经 4 视角 subagent 工作流 + 完整 API 实证复核订正)
- **★真正的主根因(此前反复误报的总病根)★**:m-team 全站限免的**权威信号是每个种 `status.promotionRule`**
  (一条 `categories/teams 为空`=全站、`discount=FREE`、窗口 `07-01~07-03` 的促销规则),但 `mteam.rs` 解析器
  **从来只看 `status.discount` 和 `mallSingleFree`、完全无视 `promotionRule`**。全站限免期绝大多数种(尤其成人区
  **89~100%**)的 `discount` 字段仍是 PERCENT_50/NORMAL,只因 promotionRule 而实际免费——却被我们判成付费、
  被 is_free 门 + min_ratio=10 付费保护整体挡死。**500 样本、5 组、100% 一致实测**:现解析 vs promotionRule 感知的
  免费判定差距——普通区 54→100、成人区 11→100、成人区第 2 页 **0→100**。
- **修复(主)**:`mteam.rs` 新增 `promotion_free()` 解析 promotionRule(生效窗口 + categories/teams 作用域匹配 +
  free 类判定),把它纳入 is_free/discount_end:原本非免费→促销使其免费(到期=促销 endTime);已免费→取较晚到期;
  无限期(0)保持无限期。新增 4 组单测(全站覆盖 / 分类与窗口作用域 / 较晚到期与无限期)。
- **实证**:部署后命中数 **28 → 251**,前 45 候选全是此前漏判的成人巨包(Met-Art 298G、Emily Willis 299G、
  Brazzers 294G、初音みのり JAV 294G、大量 Chaturbate/Brazzers/JAV 包)。**成人区限免种正确入选**。
- **顺带订正此前错误判断**:①「限免不覆盖成人区」是**错的**——成人区同样被 promotionRule id=38 全站覆盖;
  ②成人免费**不是**主要来自无限期 mall,而是来自全站 promotionRule(mall 只是少数)。

### 1b)次要 bug 同修:无限期免费被判 0 秒
- `crates/core/src/model.rs` 旧逻辑 `free_remaining_secs = if is_free && discount_end>0 {end-now} else {0}`
  把「无限期免费」(discount_end=0,如无到期日 mall 或 discount=FREE 无 discountEndTime)算成 **0 秒**,被
  `free_remaining_secs>68400` 门反向挡死。新增 `pub const FREE_UNLIMITED_SECS = 3650*86400`(有界防溢出),
  `is_free && discount_end<=0` → 给该值;单测 `free_remaining_unlimited_when_no_end`。与主修复互补
  (promotionRule 给有界到期更准;此为「确无任何到期信号」时的兜底)。

### 2)未采纳「成人区预留配额(adult_reserve)」——实证反转了前提
- 诊断综合最初建议 Layer2 给成人区预留名额,前提是「成人种小体积/少 peers → 评分垫底被饿死」。
- 但实证显示:成人种此前是被**整体拒绝、从未参与评分**;修 bug 后成人巨包因体积巨大天然评分 20-30、
  远超普通种(~0.3-1.3),**不需要预留,加预留反而挤压普通区**。故不实施(避免解决一个已不存在的问题)。
- 「下载器区域亲和(region_affinity)」作为可选路由细化保留,未做(用户未要求 a60 成人专用)。

### 3)下载器改名(config.yaml)
- `qbit` → `qbit-well404`;`qbit-r18` → `qbit-a60`。
- 安全性:下载器 id 仅为运行期标签 + 内存缓存键(cache.rs「仅内存」),托管种靠 qBit 上 tag 识别、
  按 URL 匹配实例,不落盘、源码无硬编码;改 config.yaml 即可,不孤立账目。已重启验证 2 下载器均连上。

### 4)日志文件名改 `YYYY-MM-DD.log`(logroller #19 已解决)
- logroller 0.1.11→0.1.12(为 age-based 轮转加 strftime 模板文件名,#19)。
- 本环境 crates.io 索引不可达 → 从 CDN 拉 0.1.12 源码 vendor 为 `vendor/logroller-0.1.12/` 本地 path 依赖
  (依赖集与 0.1.11 完全一致,离线可编);网络恢复后可改回 registry 版并删 vendor 目录。
- `crates/app/src/logging.rs`:文件名模板 `autopt.log` → `%Y-%m-%d.log`(活跃文件即 `2026-07-01.log`,
  次日滚动 `2026-07-02.log`、旧文件压 `2026-07-01.log.xz`)。已把 data/logs 历史文件迁到新格式并验证续写。

## 为什么
- 用户反复报告「成人区种子几乎下不下来,两个下载器都是」,此前修过多次仍复发。诊断发现历次修复全在
  **搜索层**打转(成人开关/mode 交错/限频退避),让候选「能搜到」;真凶在**准入层**(无限期免费判 0 秒 bug),
  搜索层修得再好都无用。

## 影响的文件 / 范围
- `crates/core/src/model.rs`(FREE_UNLIMITED_SECS + free_remaining 逻辑 + 单测)
- `Cargo.toml`(logroller → vendor path)、`vendor/logroller-0.1.12/`(新增 vendored 源码)
- `crates/app/src/logging.rs`(文件名模板)
- `data/config.yaml`(下载器改名)

## 注意事项 / 后续(待测/已测)
- 已测:全量 `cargo test --offline --workspace` 203 项通过;release 离线构建通过;真机部署后成人巨包入选、
  日志写入 `2026-07-01.log`、2 下载器连接正常、health 200。
- 待观察:成人 298GB 巨包是否顺利下完(无限期免费无到期压力);成人巨包霸榜后普通区/官方大种的配比是否
  需要再平衡(用户此前策略:限免囤官方大种)——目前普通剧集仍照常入选,暂不动。
- 边角风险:无限期 mall 免费若被站点中途撤销,free_until tag 会滞留 ~10 年;但每轮重扫会重解析
  mallSingleFree 状态,结束即 discount 回落 → 由既有监控转档处理(mall 中途撤销罕见,记为次要跟进)。
- 可选细化(未做,待用户确认):下载器 `region_affinity`,把成人种绑定到 qbit-a60、普通种绑到 qbit-well404。
