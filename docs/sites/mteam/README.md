# 站点：m-team

本目录（`docs/sites/mteam/`）是 m-team 的站点规范/长期知识，两篇文档：

- **本文 README**：A. API / 适配器集成参考（端点、字段映射、坑点，实现 `crates/site/src/mteam.rs`）+ B. 做种魔力公式与选种策略（autopt 选种/评分算法依据）。
- **[`api-empirical.md`](./api-empirical.md)**：以 500 个真实样本实证的 API 字段与**免费/折扣机制**（`promotionRule` 全站限免等）——排障与「为何这么解析」的一手依据。

---

# A. API / 适配器集成参考

- **实现**：`crates/site/src/mteam.rs`（`MTeamAdapter`）
- **Base**：`https://api.m-team.cc`（可经 `SiteConfig.base` 覆盖，旧域 `api.m-team.io`）
- **认证**：HTTP 头 `x-api-key: <密钥>`。密钥在 m-team 站点「控制台/实验室（API 密钥）」生成。

## 端点

| 方法 | 路径 | 用途 | 关键字段 |
|------|------|------|---------|
| POST | `/api/torrent/search` | 搜索/列表 | body: `mode`、`categories[]`、`keyword`、`pageNumber`、`pageSize`、`sortField`、`sortDirection`、`discount`、`teams[]`。返回 `data.data[]` + `data.total`。排序/过滤能力全集见下节 |
| POST | `/api/torrent/genDlToken` | 取 `.torrent` 下载直链 | form `id=<种子ID>`，返回 `data` 为带签名 URL |
| POST | `/api/member/profile` | 用户统计 | `data.memberCount.{uploaded,downloaded,bonus}` |

成功 `code` 为 `"0"`/`0`；否则 `message` 含错误原因。

### 搜索排序与过滤能力全集（2026-07-06 官方前端源码 + 最小实测确证）

此前项目只用过 `CREATED_DATE`/`SIZE`/`SEEDERS`；以下为确证的完整能力，是深挖 pass 集重设计
（guidelines/selection-algorithm §5.8）的依据：

- **`sortField` 全集**：`CREATED_DATE` / `SIZE` / `SEEDERS` / `LEECHERS` / `NAME` / `TIMES_COMPLETED`
  （配 `sortDirection`：`ASC` / `DESC`）。无效值**明确报错、不静默回落**——排序传错能立刻在响应里发现，
  可放心引用新枚举。
- **`teams` 过滤**：`teams: ["9","44"]`（**字符串**数组）= 只返回官方组种子（MTeam=9 / MWeb=44）。
  `SearchQuery.official_only`（`crates/site/src/lib.rs`）→ 适配器翻译为该字段（`mteam.rs`）；不支持
  teams 的站点忽略该标志。这是深挖「官方·最大 / 官方·最冷门」pass 的基础。
- **`discount` 过滤**：支持单档精确匹配 `NORMAL` / `PERCENT_70` / `PERCENT_50` / `FREE`。

## 字段映射（→ `TorrentView`）

| TorrentView | m-team 来源 |
|-------------|------------|
| `torrent_id` | `id` |
| `name` / `small_descr` | `name` / `smallDescr` |
| `size_bytes` | `size`（字符串字节） |
| `created_at` | `createdDate`（`YYYY-MM-DD HH:MM:SS`，**东八区**） |
| `seeders`/`leechers`/`completed` | `status.seeders`/`leechers`/`timesCompleted` |
| `discount`/`is_free` | `status.discount`（`NORMAL`/`PERCENT_50`/`PERCENT_70`/`FREE`/`_2X_FREE`） |
| `free_remaining_secs` | `status.discountEndTime` − now |
| `category`/`labels`/`topping_level` | `category`/`labels`/`status.toppingLevel` |
| `official` | `status.pickType=="official"` 或 `labels` 含「官方」（尽力而为） |
| `site_extra` | `imdb`、`douban`、`labels` 等原始字段（冗余暴露） |

## 坑点 / 注意

- **限频**：内置令牌桶（搜索 ~20/min、genDlToken ~30/min）+ 失败退避，避免封 Key。**适量使用**。
- **日请求预算（两档扫描核算，见 guidelines/selection-algorithm §5.8）**：浅扫每 15 分钟 2 pass × 2 区
  （normal+adult）= 96 轮 × 4 = 384 搜索/天；深挖每 2h 6 pass（付费门全过时 7）× 2 区 × 12 轮 =
  144~168/天——合计 **528~552 搜索/天**（≈0.38/min，远低于 20/min 桶），仍低于拆分前单档 3 pass 的
  576/天，且大免费种覆盖 100→300 名、新增官方组（teams）与需求热度（LEECHERS）两个挖掘维度。
  限免窗口内浅扫改跑激进全集、深挖跳过，请求量不变。
  genDlToken 只在真加种时消耗；加种被拒也记入 48h「已加台账」，避免同种反复白耗令牌。
- 列表不直接给 `.torrent`，每个要下的种子需先 `genDlToken`。
- 列表无 info_hash、也无可靠的「对我是否 H&R」标志：autopt 用下载器实时的做种时长/分享率自行判定 HnR（spec §5）。
- 时间为东八区，解析时已按 `+08:00` 转 unix。
- 解析容错：未建模字段塞进 `site_extra`，站点改版不致整体崩溃。
- tracker 主机 `tracker.m-team.cc` / `m-team.cc`；详情页 `https://kp.m-team.cc/detail/<id>`。

## RSS 订阅（已调研，**不接入**，2026-07-06 结论）

> 留档防止后人重复调研「用 RSS 替代/补充搜索轮询」的想法。

- 端点：`https://rss.m-team.cc/api/rss/fetch?...`，订阅链接在站点「RSS 订阅」页生成。
- **每个 item 仅含**：`guid`（=tid）、`title`、`link`（detail 页）、`description`、`pubDate`、`category`。
  **没有** seeders / leechers / 折扣 / enclosure——选种决策需要的字段全缺。
- **sign 机制**：`sign` 参数是对**全部查询参数**的签名——改任何参数（页大小、分区、teams…）签名即失效，
  须回站点页面重新生成，无法程序化调整订阅面。
- 支持 teams（官方组）过滤，但搜索 API 已确证同样支持（见上「搜索排序与过滤能力全集」），RSS 无独占能力。
- **结论 = 不接入**：RSS 拿到 tid 后仍须回搜索/详情 API 补全选种字段，请求量减负为负；且官方组日产
  仅 ~49 个种，15 分钟一轮的浅扫已足够接住新种，RSS 的「推送时效」优势没有用武之地。

---

# B. 做种魔力（魔力值）公式与选种策略

> 来源：m-team 官方 wiki《官方種子魔力獎勵公式》(`/zh-tw/official-torrent-bonus`，
> 2026-06-10 由 Mib 更新)。公式以官方为准；本节是 autopt 选种/评分算法的依据。

## B1. 每小时做种魔力总公式

$$B = B_0 \cdot \frac{2}{\pi}\arctan\!\left(\frac{A}{L}\right) \cdot \left(1 + \frac{P}{100}\right)$$

- `B`：每小时获得的做种魔力。
- 前半段 `B0·(2/π)·arctan(A/L)` 是**基础做种魔力**；后半段 `(1 + P/100)` 是**官方种子加成**。

**参数**

| 符号 | 含义 | 值 |
|------|------|----|
| `B0` | 每小时基础魔力上限 | 50 |
| `L`  | 饱和缩放参数 | 300 |
| `T0` | 时间参数（周） | 4 |
| `N0` | 做种人数参数 | 7 |

## B2. 基础做种值 A（**最多计 50 个种子**）

$$A = \sum_{i=1}^{\min(n,50)} \left(1 - 10^{-T_i/T_0}\right)\, S_i\, \left(1 + \sqrt{2}\cdot 10^{-\frac{N_i-1}{N_0-1}}\right)$$

- `Si`：种子体积（GB）。**基础项线性于体积**。
- `Ti`：种子存活时长（自发布起，单位：周）。
- `Ni`：当前做种人数。
- **关键约束：只计当前做种里贡献最高的 50 个**（`min(n,50)`）。超出部分不计基础魔力。

## B3. 官方种子加成 P（官方种子，**不受 50 上限**）

$$P = \sqrt{\;\sum_{j \in \text{官方}} \left(1 - 10^{-T_j/T_0}\right)\left(1 + \sqrt{2}\cdot 10^{-\frac{N_j-1}{N_0-1}}\right) S_j^{\,3/2}\;}$$

- 对**全部官方种子**求和，不受 50 个上限约束。
- 体积项为 **`S^1.5`（超线性）**，外层再取平方根 → 总体积净指数 `1.5×0.5 = 0.75`。
- `P` 是百分比，最终乘以 `(1 + P/100)`。

## B4. 三个因子

| 因子 | 表达式 | 说明 |
|------|--------|------|
| 时间 | `1 - 10^(-T/T0)` | 随存活时间递增，约 1 个月后趋于饱和(→1)。**发布越久越高**。 |
| 稀缺 | `1 + √2·10^(-(N-1)/(N0-1))` | 独种(N=1)=**2.414** 最大；7 人=1.14；约 13 人以上趋近 1。**做种人越少越高**。 |
| 体积 | 基础线性 `S`；官方 `S^1.5` | 官方种子单个体积越大，每 GB 贡献越高。 |

## B5. 机制特性（官方结论）

| 特性 | 说明 |
|------|------|
| **集中优于分散** | 同样总容量，集中于少数大种 > 拆成大量小种。 |
| **大种高效** | 单种每 GB 贡献随体积上升（官方 `S^0.5` 比例）。 |
| **边际递减** | 总做种量净指数 0.75 < 1，堆量回报递减。 |
| **官方额外池无硬上限** | `P` 无硬上限，但因平方根成长趋缓；官方种仍可进入基础 A 前 50，额外 P 贡献不受 50 限制。 |

### 数值范例（老种·热门：时间≈0.99、稀缺≈1.0）

| 官方种子配置 | 总体积 | 加成 P |
|---|---|---|
| 1 个 1 TB 独种 | 1024 GB | **+280%** |
| 1 个 100 GB | 100 GB | +31.5% |
| 5 个 100 GB | 500 GB | +70.4% |
| 100 个 1 GB | 100 GB | +9.95% |
| 1 个 10 GB | 10 GB | +5.59% |
| 100 个 100 MB | 10 GB | +1.77% |

> 对比：同为 100 GB，「100×1GB」仅 +9.95%，「1×100GB」达 +31.5%——**集中于大种效益显著更高**。

## B6. 对养号选种的结论

1. **魔力收益主要来自：单个体积大、做种人数少、发布较久的（官方）种子。** 与其挂大量小种凑数，不如专注少数大型冷门官方种子。
2. **基础做种只计前 50 个**——做种数接近/超过 50 时，再加低价值（非官方）种子几乎不增基础魔力；此时价值转向**官方加成（无上限）**与**上传量**。
3. **官方种子优先级最高**：独立加成、体积超线性、无 50 上限。
4. **免费(free/2xfree)** 不直接增加做种魔力，但降低做种成本（不计下载量）、且 2xfree 使**上传量**翻倍计入——故对「上传量」偏好尤为重要。

## B7. autopt 的实现映射（本站点如何喂给站点无关的评分模型）

> autopt 的**站点无关**选种/评分/准入算法见
> [`docs/guidelines/selection-algorithm.md`](../../guidelines/selection-algorithm.md)。本节说明 m-team 的上述
> wiki 公式如何标定成该算法消费的抽象排序键（`crates/core/src/scoring.rs`，纯逻辑）。

autopt 同时保留单种内层项和完整组合公式。内层项可用于发现预筛；凡是「加入一个候选、删除一组旧种」的实际
组合变更，都用 `magic_breakdown` 重算替换前后的 A、P、B。外层函数在持仓变化时不能约掉。

| 公式概念 | autopt 代码（`scoring.rs`） | 备注 |
|---|---|---|
| 稀缺因子 | `rarity(N)=1+√2·10^(-(N-1)/6)` | 与官方一致；独种≈2.414、约 13 人趋 1 |
| 基础魔力键 `a` | `base_bonus_contribution = time·S·rarity` | 与 B2 单项一致；官方种同样参与基础 A |
| 单种魔力估值 | 普通：`S·rarity·time_factor`；官方：`S^1.5·rarity·time_factor` | 回收/保活及候选精排使用的池内层贡献键 |
| 时间因子 | `time_factor(age)=1−10^(−周/4)`（T0=4 周） | 新种<1、4 周≈0.9、8 周后≈1；未知种龄→1（视为成熟） |
| 官方体积贡献 | `MagicModel::size_contribution(S,true) = S^1.5` | 与 wiki B3 根号内层一致；最终替换仍须重算完整组合 B/h |
| 完整组合公式 | `magic_breakdown = B0·2/π·atan(A/L)·(1+sqrt(Σofficial)/100)` | 候选排序与整组替换最终闸均重算 B/h |
| 50 做种上限 | A 对全部完整做种（含官方）取前 50；官方额外 P 池全量计算 | 非托管同站种也以只读视图纳入；见 [B8](#b8-非托管同站种子与-50-上限) |
| 上传量预期 | `sat(leechers,8)·swarm_competition(seeders)·折扣倍数` | 新种无实际速率，用 leechers 作需求代理、seeders 作竞争 |
| 官方识别 | 见 [`api-empirical.md` §3](./api-empirical.md#3-官方种识别独立魔力加成无-50-做种上限) | **权威信号=发布组 `team` 9/44**（非 `pickType`）；兜底种名后缀/标签 |

> **组合比较口径**：`S^1.5` 只是一颗官方种对 P 根号内部的贡献，不能除以体积后直接决定删除。
> `plan_placement` 会计算 `B_before` 与 `B_after = B(原持仓−整组 victims+候选)`。若一组小种因时间、
> 稀缺度或总贡献而更高，必须比较其收益优势与减少持仓的资源成本；零成本时只有完整 B 严格增长才替换，非零成本时按 B10 的净资源决策价值比较。

## B8. 非托管同站种子与 50 上限

用户自行下载、不归 autopt 托管的**同站**种子（按 tracker `tracker.m-team.cc` 识别）也在站点做种、
占用基础做种的 50 名额、产生魔力。autopt：

- **绝不**修改/删除它们、其体积**不计入** autopt 容量上限；
- 但把它们**计入** 50 做种上限的饱和判定（`nonmanaged_same_site()` 统计数量）；
- 同站做种总数（托管 + 非托管）≥50 → `base_saturated=true` → 选种转向官方/高上传种子。

## B9. 参考

- m-team wiki：`https://wiki.m-team.cc/zh-tw/official-torrent-bonus`
- NexusPHP 做种公式（m-team 基于 NexusPHP）。

## B10. 小种、饱和与持仓数量

基础 B 的 50 是渐近上限，不是挂满 50 个种就达到 50。A=300 时基础 B=25；达到 90% 需 A≈1894。即使 50 个成熟、独种的 1 GiB 小种，最大 A≈120.71，基础 B≈12.18。官方 P 加成独立，但单种 1.5 次幂累加后外层平方根，不能把小种“单位空间内层键很高”当作组合已经吃满魔力。

完整账号收益继续按 B1 公式计算；未知种龄视为成熟是估算假设，不代表站点实际到账或当前全部在线。有限活动槽只对活动组合产生魔力，不可把暂停库存的理论总收益当作实时收入。

选种同时约束种数：默认仅上行 64、其余 500 个托管持仓，可配置。魔力清理优先移除对全账号 B/h 损失最小的旧种，不给官方小种无限保留豁免。默认每新增一个种至少带来 0.02 B/h 组合收益，合并多个小种可用减少的种数成本抵扣少量收益损失。该成本是用户可调的资源偏好，非站点公式参数；必须与“真实 B”分别报告。更大的成熟稀缺种通常有更好的每槽收益，但小种组合若收益优势明显，仍可胜过年轻大种。

## 临时种子下载链接与下载器 DNS（2026-10-31）

`genDlToken` 返回的是有有效期的签名链接，不是已经取到的 .torrent。qBit URL 加种的 200/Ok 可能只表示后台开始请求；远端解析不了 api.m-team.cc 时会稍后失败，而 autopt 本机站点 API/取种仍正常。内置适配器改在本机立即取回有效 .torrent，再经 multipart 上传下载器，并定向确认 hash 与管理标签；不修改远端 DNS、不把旧过期签名链接重放为下载源。HTTP 200 的 JSON 过期/拒绝响应不能作为种子转交。取回文件使用同站点代理、30s 超时和 32MiB 上限，不把 API key 转发到下载链接，不把签名 URL 打进错误日志。
