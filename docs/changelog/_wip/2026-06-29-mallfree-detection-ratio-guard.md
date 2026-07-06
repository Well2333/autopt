# WIP：mallSingleFree(魔力商城单种免费)检测 + 默认排序发现 pass + 分享率保护强化

分支 `feat/platform-hardening` 草稿（合并时收敛进正式 changelog）。

## 背景
用户指出种子 944964 明显是成人区 free 种，autopt 却屡次报告「成人区没有 free 种」。

## 根因（接口取样定位）
m-team 有**两套独立 free 机制**：
1. 站点折扣 `status.discount`（FREE / 2X_FREE）——原检索/检测只认这套。
2. **魔力商城单种免费 `status.mallSingleFree`**（用户花魔力为单种开限免）：开启后
   `discount` 字段**仍是 PERCENT_50**，但下载量同样归零＝等效免费。

只看 `discount` → 这类种全被判为付费而漏选；且这类种**被置顶（toppingLevel>0）**，
按「最新/最大/discount=FREE」三种检索都搜不到（944964=696G 排在成人区 6TB 大包之后）。

## 做了什么
- **检测**：`crates/site/src/mteam.rs::parse_torrent` 读 `status.mallSingleFree`，
  `status==ONGOING` 且 `endDate>now`（或为空）时覆盖为 `Discount::Free` 并取 endDate 作 free 截止。
  新增单测 `mall_single_free_counts_as_free`。
- **发现**：搜索列表 status 含 mallSingleFree（无促销时为 null）；置顶/促销种只有**省略 sortField
  走站点默认排序**才会排到最前。故：
  - `crates/core/src/free_window.rs::SearchPlan.sort_field/sort_dir` 改 `Option`，新增一条
    **默认排序 pass（sort_field=None）**；
  - `mteam.rs` 改为 sort_field 缺省时**整体省略** sortField/sortDirection（原默认 CREATED_DATE）。
  - 实测：默认排序成人区 page1 头 10 条全是 mall 免费种。
- **分享率保护强化**：`crates/app/src/orchestrator/mod.rs` 抽出纯函数
  `should_pause_for_ratio(breached, progress, active_free)` = breached && 未下完 && 无有效 free 凭证；
  原来只暂停带 `autopt:paid` 标签者，现覆盖 paid 标签丢失 / free 过期 / 历史遗留的下载种；
  有效 free 期（free_until>now）豁免。新增单测 `pause_for_ratio_only_unprotected_incomplete`。

## 分享率「往下掉」诊断结论
- **qBit 全局 ratio(0.13) ≠ m-team 站点分享率**：qBit 把免费下载字节也计入 → 数字难看但与站点无关。
- 真实 `profile.shareRate ≈ 1.80`（up 499G / down 273G counted）；免费下载不计 m-team downloaded。
- 当前在管 6 个未下完种**全部为真·免费**（接口逐一核实 discount=FREE）→ **无非免费未下完种可移除**。
- 历史下跌来自早期下完的 paid 官种（下完后撤 paid 标签）；当前 paid 已被 `min_ratio=10`>`1.80` 门控挡死，
  分享率将随做种回升。

## 验证
- `cargo test --workspace`：全绿（site 9 / core 81 / app 51 / downloader 11 / 其余 20）。
- 重建 release、热重启线上（PID 重启），`/api/dashboard` 正常：managed 112、已连、ratio≈1.80。
- 诊断仅少量接口取样，未批量/泄露 key；含凭据的临时脚本已删。

## 追加：成人区零选种的真因 = 站点限频饿死（2026-06-30 续）
用户反映「仍没有任何成人区种子被选」「上行利用率也变差」。读线上日志定位：**不是选种/评分问题**，
而是 **m-team 限频「請求過於頻繁」把成人区饿死**：
- 原检索每轮每区跑 5 个 pass、令牌桶 `per_minute(20)` 容量 20＝**无间隔突发**，一轮十余次搜索瞬时打满站点
  滚动窗口；且**成人区永远排在 normal 之后**，normal 跑完配额即耗尽 → adult 每轮「0 个去重候选」。
- 上行变差同源：被限频的 pass 里也含「刷上行」候选（新种/有人下载的免费种），一并丢失 → 持仓偏向无人下载的
  大做种、瞬时上行低。

修复：
- `crates/site/src/ratelimit` 用法：搜索令牌桶 `per_minute(20)`→`TokenBucket::new(1.0, 0.4)`（**容量 1 无突发**、
  每 2.5s 补 1），严格拉开请求间隔。
- `mteam.rs::search` 加**限频重试**：`is_throttled`（message 含「頻繁/频繁」）时退避 **8s 重试一次**（仅一次，
  避免火上浇油），仍失败交由交错 + 下一轮补偿。新增单测 `throttle_detected_for_retry`。
- `orchestrator` 扫描循环**改为交错各区按 pass 轮发**（plan 外层、mode 内层）：各区 base pass 最先发出，
  即便后续撞限频，成人区也已拿到最重要候选，不再被 normal 耗尽配额而清零。
- `free_window::search_plans` **精简 5→3 个 pass**：最新(base)＋默认排序(发现 mallSingleFree 置顶种)＋免费·最大；
  移除「免费·最新」(与 base 最新重叠)与「最大·不限折扣」(仅付费下载有意义、默认关)。pass 顺序＝优先级。
- 自检纪律：诊断阶段曾考虑突发探测站点真实限频阈值，被安全分类器按「绝不过量调用 m-team」拦下（正确）；
  改为保守配置，不靠压测。本会话自身的诊断/反复重启/dry-run 也是窗口被打满的重要原因。

### 追加注意 / 后续
- 移除「最大·不限折扣」pass 后，开启付费下载(allow_paid_download)时大体积非免费官种发现会变弱；
  待确有付费需求时改为「仅 paid_ok 时追加该 pass」。
- 限频阈值未实测（不压测站点），当前为保守值；若稳定无「頻繁」可逐步加回 pass / 提速。
- 评分用**瞬时** upload_speed + idle_penalty，可能把暂无 leecher 的优质大官种判低值而回收（churn）；
  与回收用 `value_per_gb`(按体积摊薄、偏向淘汰大种)叠加，可能影响上行持续性——待观察，必要时改用上行潜力/EMA。
