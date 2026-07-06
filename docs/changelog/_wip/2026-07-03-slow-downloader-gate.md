# WIP：慢下载器门控 + 卡死告警 + 推送修复（限免临期事故）

分支：feat/platform-hardening（延续）

## 背景事故
全站限免窗口期间，用户发现 **qbit-a60 大量下载排队中**、**qbit-well404 无下载且上行不满**。

排查结论：
- **qbit-a60（魔力盒）真实下载吞吐极慢**（~100KiB/s，实测 0；NAS 侧 `max_connec=500` 连接池打满、
  outbound 连不上 seed），但配置 `dl_limit=30MiB/s`。加种门控用**名义 dl_limit** 算带宽预算 →
  高估容量约 100 倍 → 限免期猛加 40 个大种（200GiB）全卡 ~0% → 临期停载逻辑把它们限速到 1B/s
  成僵尸堆（=用户看到的"排队中"）。**根因在 NAS 网络，autopt 只能少加种适配。**
- **qbit-well404 无下载=设计使然**（`reorder_and_deselect` 加种秒变做种）；**上行不满**因手上种多已冷
  （仅 16/88 有 leecher）+ 关文件策略限制可供分块。属策略调优，未擅改。

## 做了什么
1. **加种门控改用「需求感知实测吞吐」**（病根修复）：新增 `crates/core/src/bandwidth.rs`
   纯函数 `effective_dl_rate(nominal, ema1h, committed)` = `if committed ≥ nominal×60s
   { min(nominal, 近1h下行EMA) } else { nominal }`。`committed`（在途未下完字节）作判别：
   空闲快盒（committed≈0）用名义速率不误伤；有 backlog 却跑不快的慢盒按实测封顶。
   `orchestrator/mod.rs` 装配循环接入 `DlCache.dl_ema_disp` 最长档（1h），门控（原 mod.rs:798）改调该函数。
2. **卡死下载器告警**（边沿触发·重启安全）：`is_throughput_starved` → 某盒 backlog 大但近 1h 实测 <1/10
   名义 → 每小时至多一次 warn + 推送，告知实测/配置比值 + 疑似 NAS 原因。判据全取实时/持久值，无内存计时器。
   `AppState` 加 `stuck_warn_at` 去重表。
3. **修复警告推送占位符 bug**：新告警原用 `.var("downloader"/"detail")`，而 `warning` 事件模板是
   `[{scope}] {message}` → 推送显示原始占位符。改为填 `scope`/`message`。已审计全部通知 emit 点，仅此一处不匹配。

## 为什么不手动删现存僵尸
限免**窗口内删下不完的种会释放字节预算 → 同种被 scan 立刻 re-add**（多代理评审确认）。靠现有自愈：
窗口结束 → 过期 `dlrate_free_<ts>` 标签转 `dlrate_full` → is_paid → 规则2 对进度<50% 删
（`mod.rs:1365-1372`/`1401-1425`）。a60 那 41 个僵尸在窗口结束（~2h 内）自动清理。

## 影响的文件
- `crates/core/src/bandwidth.rs`（新）+ `crates/core/src/lib.rs`（导出）
- `crates/app/src/orchestrator/mod.rs`（EMA 接线、门控速率、卡死告警）
- `crates/app/src/state.rs`（`stuck_warn_at` 去重表）

## 测试/验证
- core 130 passed（含 bandwidth 5 新测）、app 53 passed。release 构建 OK。
- 线上部署验证：重启后 a60 不再被加种；卡死告警正确触发（"实测 0KiB/s vs 30MiB/s 1/999、在途 200.9GiB"）；
  推送模板修复后按 `[scope] message` 渲染。

## 已知残留 / 后续
- a60 队列清空后 committed 掉回 0 → 下个限免窗口首轮又会用名义值过量加一批才收紧（single-batch 抖动，
  add_cap 封顶，可接受）。**真解须用户修 a60 NAS 网络**（提高 max_connec / 修端口转发 / 或下调该盒 dl_limit）。
- well404 上行不满：可考虑对 well404 关闭 `reorder_and_deselect`（关文件降低可供分块）+ 加快冷种滚动替换（待用户定夺）。
- m-team API 偶发 429「請求過於頻繁」（限免期 discover_pages=6 搜索更密）——与本次改动无关，观察项。

## 多代理评审
本次逻辑改动经 3 个子代理"是否合理/放哪层/失败模式"评审（feature-changes-need-subagent-scoping-review 规矩）；
核心结论：实测吞吐下沉 core 纯函数、committed 作快慢盒判别、窗口内 PAUSE 窗口后删、告警重启安全。

---

# 追加：well404 上行未满 → 冷种主动换热种（同分支）

## 背景
用户指"关文件刷上传策略有问题"致 well404 上行未满。经 2 个子代理评审**证伪该归因**：关文件在 well404 上 0 触发（保魔力 fail-closed），且关的本是泛滥文件（上传价值≈0）——**关文件是省盘手段、不产上行**。**真因（读码确证）**：autopt 换种只由"字节 cap 溢出"触发，且**在管种去留评分几乎不看实时 leecher**（leechers 只喂候选打分）→ well404 装满"有魔力但没人下"的冷种，只要没撑破 1.65TB 就永不换热种。

## 做了什么（用户拍板：冷种主动换热种；关文件维持不动）
- 新增 `crates/core/src/scoring.rs::select_cold_rotation`（纯函数+2 单测）：**仅偏好上传(prefer_upload)下载器**用。删"当前无人下(leechers==0)+几乎不产上传(upload_value<0.10)+做种≥24h"的冷种（**即便仍在魔力槽内**——上传盒目标是喂满上行而非抱魔力冷种）。官方/H&R未满/受保护/新种(<24h)排除；按 upload_value 升+size 降排序；每轮每盒封顶 5（`COLD_ROTATE_CAP_PER_CYCLE`）。较僵尸清理多要求 `leechers==0`（更强"无需求"证据），较僵尸清理去掉"槽外"要求（也清槽内冷种）。
- `reclaim_account` 加第③删除通道（空间压力/槽外僵尸/冷种换热种），gated `dl.preference==PreferUpload`。
- 新常量 `COLD_ROTATE_PROTECT_RECENT_SECS=24h`（比僵尸 6h 更长，因冷种轮替更激进）。

## 为什么不动关文件
评审结论：关文件该由**磁盘吃紧**触发、不背"填上行"KPI；它 0 触发也非低上行主因。用户选择维持现状。

## 影响文件
- `crates/core/src/scoring.rs`（select_cold_rotation + 常量 + 测试）
- `crates/app/src/orchestrator/mod.rs`（reclaim 第③通道 + COLD_ROTATE_CAP_PER_CYCLE）

## 验证
- core 131 passed（含 cold_rotation 测试）、app 53 passed；release 构建 OK；部署 PID 2339313。
- 部署时 well404 上行已达 97%(2969/3072KiB/s,限免高需求)→ 冷种换热种正确删 0（有需求=不冷）；待需求回落自动轮替。

## 已知残留 / 后续
- max_active_torrents(90 种子数上限)感知未做——冷种轮替腾位已间接缓解 88/90 拥堵；若仍不足再加 count-cap 感知。
- 限免期搜索 429 节流未做（次要瓶颈）。

---

# 追加 2：纠正 a60 误诊 + 上行「广度」修正 + 规范同步（2026-07-04）

## 背景（用户纠正）
用户指出两处误判：①上行满速受 **peer 广度**约束（少数热种喂不满，需足够多有 leecher 的种同时在传），我之前只提「冷种」太浅；②把 a60 报成「网络/端口转发坏了」是**误诊**。

## 查实（现场数据）
- **a60 非网络故障**：限免结束后 a60 仅 2 个下载种、下速 3.6MiB/s（健康）；371 做种里 **321 个 0 连接**（靠 tracker announce 赚魔力、不占实际连接），total_peer_connections 仅 117/500。→ 之前「下不动」是**限免期 43 个并发下载 + 大量种挤爆 500 连接上限**（我过量加种所致），非网络。measured 吞吐门控已从源头限制并发加种 → 连接不再爆 → 下载恢复。
- **well404 非 count/byte 满**：72 托管种、字节 78%、83/90 数量、79/83 历史有上传。低上行是**限免结束后外部需求下降**（窗口内曾 97%），非策略失败。

## 做了什么
1. **纠正 a60 告警措辞**：卡死告警不再说「网络受限/端口转发」，改为「**该盒种子数超出连接预算(max_connec)、下载种抢不到做种者连接**」为首要成因，建议提高 max_connec/启用下载队列/减少常驻种，排除后再查网络。
2. **冷种换热种改为「广度保持 swap-driven」**：加触发门 `preference=PreferUpload && 托管字节 ≥ capacity_cap×0.85`。**有空位时绝不删冷种**（冷种可能回暖，删了缩小可服务池损广度）——有空位应靠 scan 继续加热种填满(fill)，只在接近装满、需腾位换更热的种时才 swap。新常量 `COLD_ROTATE_FULLNESS_PCT=0.85`。
3. **规范同步（§1 硬性，guideline_changed=true）**：`docs/guidelines/selection-algorithm.md`：重写 §5.5（旧 `free_window_fits` 悲观模型 → 全局字节预算 + 需求感知实测吞吐 + 临期收尾 + 吞吐饥饿告警）、更新 §5.2.1、新增 §6.4（上传盒广度保持冷种换热种）。**修正了自上一轮 byte-budget 改造起就滞后的规范**。

## 影响文件
- `crates/app/src/orchestrator/mod.rs`（告警措辞、冷种换热种 near_full 门 + FULLNESS_PCT 常量）
- `docs/guidelines/selection-algorithm.md`（§5.5 重写 / §5.2.1 / §6.4 新增）

## 验证
- core 131 + app 53 passed；release 构建 OK；部署 PID 2569925（上行 93%）。

## 规范同步（guideline_changed = true）
- `docs/guidelines/selection-algorithm.md`：§5.5 全局字节预算+实测吞吐门控与临期收尾（取代旧 free_window_fits）；§5.2.1 对齐；§6.4 上传盒广度保持冷种换热种。补齐了 byte-budget/measured-gate/cold-rotation 三项自实现以来未同步的规范。

---

# 追加 3：种子数上限(count-cap)感知（2026-07-04）

## 背景（数据确证）
well404 卡在 **89/90 种（qbit max_active_torrents 队列上限）但字节仅 78%** → count-capped 非 byte-capped。autopt
只按字节管理、不知 qbit 种子数上限 → 满手冷种（88 个 complete 但每个 ≤1 leecher）换不掉、新热种进不来（加进去 qbit 只排队不做种）。上行仅 0.22/3MiB/s。诚实前提：真上行受站点需求约束（限免结束需求跌），count-cap 只让「有需求时能装满最热的 N 个」，不能凭空造需求。

## 做了什么（经子代理评审：max_torrents 应实时读 qbit 而非配置字段=架构 §2.1 单一事实源）
1. **`Downloader::active_torrent_limit()`**（trait default None + qbit 实现读 `/app/preferences`）：派生有效 active
   上限 = `queueing_enabled ? min(max_active_torrents, max_active_uploads 取正) : None`。纯函数 `parse_active_torrent_limit` +5 断言测试。非 qbit 后端 default None 优雅降级（架构 §9）。
2. **冷种换热种触发补 count 门**：`reclaim_account` 记录各盒种子总数 `dl_total_count`；`near_full = byte_full(≥cap×0.85) || count_full(种子总数+2 ≥ active上限)`。**仅上传盒读取/用它**（顺带只对上传盒发这次 prefs 请求）；魔力盒(a60)绝不按种数删。
3. 未做（follow-up）：admission 侧「达上限就不加」阻挡（现靠冷种换热种腾位+下轮补，短暂 overshoot 到 qbit 排队无害）。

## 影响文件
- `crates/downloader/src/lib.rs`（trait 方法）、`crates/downloader/src/qbittorrent.rs`（实现+parse+测试）
- `crates/app/src/orchestrator/mod.rs`（dl_total_count + near_full count 门 + 常量）
- `docs/guidelines/selection-algorithm.md` §6.4（补 count 触发条件）

## 验证
- downloader 7 + core 131 + app 53 passed；release OK；部署 PID 2598622。**live 效果待一个 reclaim 周期 + 有热候选 + 有需求方能显现**（诚实：count-cap 是必要非充分，上行终究 demand-bound）。

## 未做的（我尝试过但被正确拦下）
- 曾尝试直接改 well404 qbit 的 max_active_torrents（让字节 cap 成为约束的最简解），被 auto 模式正确拦截（不该擅改用户生产设置）→ 改为 autopt 自身 count 感知（更稳、不碰用户 infra）。
