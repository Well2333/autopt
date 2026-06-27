# 站点适配：m-team

> 本文是 **API/适配器集成参考**（端点、字段映射、坑点）。做种魔力公式与选种策略另见
> [`docs/research/mteam-seeding-bonus.md`](../research/mteam-seeding-bonus.md)。

- **实现**：`crates/site/src/mteam.rs`（`MTeamAdapter`）
- **Base**：`https://api.m-team.cc`（可经 `SiteConfig.base` 覆盖，旧域 `api.m-team.io`）
- **认证**：HTTP 头 `x-api-key: <密钥>`。密钥在 m-team 站点「控制台/实验室（API 密钥）」生成。

## 端点

| 方法 | 路径 | 用途 | 关键字段 |
|------|------|------|---------|
| POST | `/api/torrent/search` | 搜索/列表 | body: `mode`、`categories[]`、`keyword`、`pageNumber`、`pageSize`、`sortField`(`CREATED_DATE`/`SIZE`)、`sortDirection`(`DESC`/`ASC`)。返回 `data.data[]` + `data.total` |
| POST | `/api/torrent/genDlToken` | 取 `.torrent` 下载直链 | form `id=<种子ID>`，返回 `data` 为带签名 URL |
| POST | `/api/member/profile` | 用户统计 | `data.memberCount.{uploaded,downloaded,bonus}` |

成功 `code` 为 `"0"`/`0`；否则 `message` 含错误原因。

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
| `site_extra` | `imdb`、`douban`、`labels` 等原始字段（冗余暴露） |

## 坑点 / 注意

- **限频**：内置令牌桶（搜索 ~20/min、genDlToken ~30/min）+ 失败退避，避免封 Key。**适量使用**。
- 列表不直接给 `.torrent`，每个要下的种子需先 `genDlToken`。
- 列表无 info_hash、也无可靠的「对我是否 H&R」标志：autopt 用下载器实时的做种时长/分享率自行判定 HnR（spec §5）。
- 时间为东八区，解析时已按 `+08:00` 转 unix。
- 解析容错：未建模字段塞进 `site_extra`，站点改版不致整体崩溃。
