# 一级规范：数据分级刷新架构（as-is）

> 单一事实源（CLAUDE.md §1）。本文**只**描述「下载器/站点数据按数据量+时效分级刷新」的架构：T1/T2/T3
> 下载器层级 + 站点数据层级、上行 EMA 平滑、上行饱和百分比、各级读什么/为什么、以及 `RefreshConfig` 旋钮。
> 选种/评分/准入/回收如何**消费**这些数据见 [`selection-algorithm.md`](./selection-algorithm.md)；整体架构见
> [`architecture.md`](./architecture.md)。代码事实源：`crates/app/src/cache.rs` +
> `crates/app/src/config/mod.rs::RefreshConfig`。

## 1. 目标

按「数据量 / 时效」分级刷新，**少访问、高准确**：高频拿便宜的小数据（速度、正在下载的种子），低频拿昂贵
的大数据（全量列表）或受限速的站点数据。实时决策读**新鲜且平滑**的内存缓存，写操作后失效相应项。所有
事实缓存**仅内存、不落盘**。上传生命周期的计数差分/退出时钟另存小型私有台账，避免重启重置硬期限；它不缓存下载器列表或站点事实。队列设置缓存同时保留全局及每种连接上限，关队列仍保留连接配置。

## 2. 缓存结构（`cache.rs`，仅内存）

- 每个下载器一份 `DlCache`，键 `(account_id, downloader_id)`：
  `speed`(全局上/下行速度+限速)、`up_ema`(平滑上行)、`saturated_since`(连续上行饱和起点)、`free_space`、
  `downloading[]`(仅正在下载的种)、`full_list[]`(全部种子)、各级 `t1_at/t2_at/t3_at`(最后更新 unix 秒)。
- 站点数据 `SiteInfo`，键 `(account_id, torrent_id)`：`seeders / leechers / official`（魔力计算用）。由
  扫描的搜索结果**顺带填充**（零额外站点请求），并按账号做估算容量裁剪，默认每账号 200MiB。
- tracker 归属索引 `TrackerIndex`，键 `(account_id, downloader_id)`：当前账号站点 tracker 命中的 info_hash 集合。
  由已有全量列表刷新顺手维护，供接管、在管拼装、仪表盘、手动操作和监控/回收复用，避免同一下载器混挂多站时
  误管其他站点种子。

后台轮询 `cache::spawn` 按各级频率刷新；消费方（扫描/回收/监控/仪表盘/门控）读缓存，缓存冷则当次接口兜底。

## 3. 下载器数据三级（本地，不受站点限速）

| 级别 | 数据 | 量 | 接口 | 默认 | 范围 | 读它的目的 |
|---|---|---|---|---|---|---|
| **T1 实时** | 全局上/下行速度+限速；仅「正在下载」的种子 | 极小/小 | `speed_info()` + `list_downloading()` | **10s** | 1–60s | 上行 EMA 与饱和判断、free 窗口下载竞争估算 |
| **T2 常规** | 磁盘可用空间 | 极小 | `free_space()` | **60s** | 10–600s | 空间/配额准入 |
| **T3 全量** | 全部种子列表（全字段）及队列设置 | 大/小 | `list()` + `queue_settings()` | **300s** | 60–3600s | 在管视图、用量统计与活动槽预算；加/删/暂停/恢复后列表失效重取 |

> T1 只取「正在下载」的活跃子集（轻量），避免每 10s 拉全量；全量走低频 T3。

tracker 连通性抽查复用 T3 周期，由现有 scan/monitor/reclaim 触发并共享缓存，不新增定时循环。每账号/下载器最多抽查 3 个同站种，每请求限时 5s，只访问下载器 API，不额外访问站点；记录规范化成功/DNS/网络/未知状态及采样时间。故障只隔离该实例，并保护上传观察时钟，详见选种算法的 tracker 故障保护。

## 4. 站点数据级（走站点 API，受令牌限速）

- 内容：每个在管种子的当前 `seeders / leechers / official`（体积下载器已有）——回收时算魔力价值用。
- 当前实现**零额外请求**：扫描的搜索结果顺带写入 `SiteInfo` 缓存（`put_site`），回收时 `get_site` 读出补全
  `ManagedView`（下载器不提供这些字段）。
- `RefreshConfig.site_secs` 默认 **600s（10min）**、范围 60–3600s，为「专门批量拉站点数据」的刷新周期预留
  旋钮；受站点令牌用量护栏约束。站点数据变化慢，10min 延迟可接受。
  > 站点若无「我的做种/已完成」批量端点（如 m-team 待确认），则按 tid 分批 search，仍以最少请求拿最多数据。
  > 具体端点能力属站点适配层，见 `docs/sites/<站点>/`。

## 5. 上行 EMA 平滑与饱和判断

- **EMA**（`DlCache::observe_upload`）：每次 T1 采样 `up_speed` →
  `ema = α·sample + (1−α)·ema`，`α = dt/(window+dt)`（`dt`=距上次采样间隔，权重随间隔自适应，避免间隔不均
  失真；首采直接取值）。平滑时间窗 `ema_window_secs` 默认 **60s**、范围 5–600。
- **饱和判断**（`DlCache::upload_saturated(frac)`）：`up_ema ≥ up_limit × frac`；无已知上传限速则视为未饱和。
  阈值 `upload_saturation_pct` 默认 **90%**、范围 50–100。
- **连续饱和起点 `saturated_since`**：每次 T1 采样后维护——`upload_saturated` 为真且尚未记录 → 记下
  当前时刻；转为不饱和 → 清空。消费方（上行饱和门控）据此判「账号内全部已设限速盒**连续**饱和 ≥24h」→
  取消极高价值破例、只换不进（selection-algorithm §5.3）。仅内存、重启重计——丢失只是延后重新触发
  「只换不进」，安全方向。
- 上行饱和判断一律用 `ema`（不用瞬时值），避免瞬时抖动误判。它仅用于挡「刷上行」候选（极高价值破例），
  消费逻辑见 [`selection-algorithm.md`](./selection-algorithm.md) §5.3。
- **吞吐饥饿判定**（`bandwidth::is_throughput_starved`，消费 T1 的近 1h 下行 EMA `dl_ema_disp`）**三重
  判据**：①**有源** committed backlog 大（无源在途另计、不算需求——没源本来就下不动）②近 1h 下行
  EMA < 名义限速 1/10 ③实测 < 绝对地板 **5MiB/s**（≥5MiB/s 一律不算「下不动」，防「名义限速填得越高
  越容易误报」）。详见 selection-algorithm §5.5。

## 6. `RefreshConfig` 旋钮（全局默认）

`crates/app/src/config/mod.rs::RefreshConfig`，存于 `config` blob，每字段 `#[serde(default)]`，`clamped()`
把各值夹到下表范围：

| 字段 | 默认 | 范围 | 含义 |
|---|---|---|---|
| `t1_secs` | 10 | 1–60 | T1 实时刷新周期 |
| `t2_secs` | 60 | 10–600 | T2 可用空间刷新周期 |
| `t3_secs` | 300 | 60–3600 | T3 全量列表刷新周期 |
| `site_secs` | 600 | 60–3600 | 站点数据刷新周期 |
| `ema_window_secs` | 60 | 5–600 | 上行 EMA 平滑时间窗 |
| `upload_saturation_pct` | 90 | 50–100 | 上行饱和阈值（占限速百分比） |

后台轮询节拍取 `t1_secs` 但夹在 [2,10]s，避免空转或太迟。

> 设计预留「全局默认 + 下载器独立覆盖」（下载器默认沿用全局）；当前实现为全局级，下载器级覆盖为后续阶段。
