# m-team API 参考(以实证为准)

> 目的:把 m-team API 的真实字段与**免费/折扣机制**一次性讲清,避免反复凭单点现象误判(历史上「成人区下不到」
> 反复误报的总病根,就是漏解析了 `promotionRule` 这个全站限免字段)。
> 数据来源:2026-07-01 全站限免期间对 `/api/torrent/search` 的 500 个真实样本(normal/adult × 默认/FREE过滤/多页),
> 每项结论均标注实测占比。字段 schema 见文末。

## 1. 鉴权与连通(重要坑)
- Base:`https://api.m-team.cc`,搜索 `POST /api/torrent/search`(JSON),会员资料 `POST /api/member/profile`。
- 鉴权头:`x-api-key: <api_key>`。
- **必带 `User-Agent: autopt/0.1`**——否则 `api.m-team.cc` 直接返回 **302**(nginx 重定向),看起来像"接口挂了"。
  (本项目 `crates/site/src/mteam.rs` 的 client 已设 UA;手动 curl 诊断时务必带上。)
- 详情端点 `/detail/...` 会 302,**不要调**;一切以 search 列表 + 内存缓存为准,且**绝不批量/高频调用**(站点限频)。

## 2. 三套「免费(免下载量)」机制 —— 必须全解析,缺一即误判

一个种是否"免费(下载不计量)"由**三套独立机制**决定,`is_free = 任一成立`。**只看 `discount` 字段会漏掉大头。**

### (a) 种子自身折扣 `status.discount` + `status.discountEndTime`
- `discount ∈ {NORMAL, PERCENT_50, PERCENT_70, FREE, _2X_FREE}`;`FREE/_2X_FREE` 即免费。
- `discountEndTime`:该折扣到期时刻("YYYY-MM-DD HH:MM:SS" 东八区);**可能为 null/空**(=无明确到期)。

### (b) 魔力商城单种免费 `status.mallSingleFree`(第二套 free)
- 用户花魔力为**单个种**开限时免费。开了之后 `discount` 字段**仍可能是 PERCENT_50**,但下载量同样归零。
- 判定:`status == "ONGOING"` 且(`endDate` 为空=无限期,或 `endDate > now`)。`endDate` 空 ⇒ 无限期免费。
- 成人区历史上不少"免费种"来自此机制,但**不是主力**(见下 c)。

### (c) 站点级/分类级促销 `status.promotionRule` —— ★全站限免的权威信号,曾被完全漏解析★
- 结构:`{id, categories:[], teams:[], discount, startTime, endTime, operator:"System(Mall)"}`。
- **作用域**:`categories` 空 ⇒ 全站;非空 ⇒ 须含本种 `category`。`teams` 同理(空=全部发布组)。
- **生效**:`startTime ≤ now ≤ endTime`。`discount` 为 `FREE/_2X_FREE` 才算免费促销。
- **实测(2026-07-01 全站限免)**:500 样本 **100%** 带同一条 `id=38, categories=[], teams=[], discount=FREE,
  窗口 07-01 00:00~07-03 23:59` ⇒ **全站(含成人区)所有种此刻免费**,与 `discount` 字段无关。
- **关键教训**:全站限免期,多数种 `discount` 字段仍是 PERCENT_50/NORMAL,只因 promotionRule 而免费。
  只看 discount 会把**普通区 46%、成人区 89~100%** 的免费种误判为付费 → 被 is_free 门 + 付费保护(min_ratio)挡死。

### autopt 的有效免费计算(`crates/site/src/mteam.rs::parse_torrent`)
优先级/合并:先取 `discount`+`discountEndTime`;`mallSingleFree` ONGOING → 覆盖为 Free(端=endDate,空=无限期 0);
`promotion_free()`(promotionRule 生效且作用于本种)→ 原本非免费则免费(端=促销 endTime)、已免费则取**较晚**到期、
无限期(0)保持无限期。最终 `model.rs`:`is_free && discount_end<=0` → `FREE_UNLIMITED_SECS`(≈10 年,兜底"无任何到期信号")。
> 结论:effective_free = discount(FREE) ∨ mallSingleFree(ONGOING) ∨ promotionRule(生效且覆盖本种)。

## 3. 官方种识别(独立魔力加成、无 50 做种上限)
- **正确信号 = 发布组 `team`**:MTeam=`team 9`、MWeb=`team 44`。**`status.pickType` 不标识官方**(官方种也是 "normal")。
- 兜底:种名后缀 `-MTeam`/`-MWeb`、labels 含「官方/official」。

## 4. 检索要点(否则漏种)
- 免费种**不在**「最新(CREATED_DATE)/最大(SIZE)」排序里(尤其成人区)。须:①`discount:"FREE"` 过滤 pass;
  ②**省略 sortField 走站点默认排序**(mallSingleFree/促销置顶种只在默认排序头部)。
- 各区(normal/adult)**交错按 pass 轮发**,避免成人区被普通区耗尽站点滚动配额而饿死。
- 限频("請求過於頻繁"/code 1):退避 8s 仅重试一次;令牌桶保守(无突发)。**绝不压测限频阈值。**

## 5. 校验方法(复核用)
一次性诊断脚本:带 `x-api-key`+`User-Agent: autopt/0.1` POST `/api/torrent/search`,body `{mode, keyword, pageNumber,
pageSize, [discount], [sortField/sortDirection]}`。对 normal/adult × {默认排序, discount=FREE} 各取 1 页(pageSize 100),
统计 `discount` 分布、`discountEndTime` 空/有、`mallSingleFree` ONGOING、`promotionRule` 生效性与作用域。
**多次/多页交叉验证一致性**,勿凭单条推断整体。(api_key 只在本地诊断用,绝不进软件/日志/WebUI。)

## 6. 字段 schema(search 返回的单个 torrent,2026-07-01 实测)
**顶层**:`id, name, smallDescr, size(字节字符串), category, team(官方组 id), createdDate, labels/labelsNew,
imdb/douban, source/standard/medium/videoCodec/audioCodec, numfiles, imageList, hasChineseSubtitle, dmmCode/dmmInfo(成人),
countries, status{...}` 等。
**status**:`discount, discountEndTime, mallSingleFree{status,endDate,isAdult,...}, promotionRule{categories,teams,discount,
startTime,endTime,...}, seeders, leechers, timesCompleted(完成数), toppingLevel/toppingEndTime(置顶), pickType, views, hits,
banned, visible, status` 等。
> autopt 建模了其中的选种相关字段,其余原始字段进 `TorrentView.site_extra` 供规则引擎按需匹配。
