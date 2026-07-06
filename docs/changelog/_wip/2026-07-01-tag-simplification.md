---
date: 2026-07-01
branch: feat/platform-hardening
type: refactor
scope: core, downloader, orchestrator, http, observe, web
guideline_changed: false
---

# 标签精简：去掉 src:scan/adopt 区别 + tid 改由种子 comment 派生

## 做了什么
- **移除来源区别**：删除 `SRC_SCAN`/`SRC_ADOPT` 常量与打标签（download_one / adopt）、`assemble` 的 `autopt:src:` 过滤、
  前端 Torrents 的「来源」筛选组。托管即一视同仁，ROOT 标签 `autopt` 已标识 autopt 托管。经评审复核：被移除死种
  删除逻辑只看 ROOT + tracker 未注册，零 src 依赖，移除不破坏任何行为。
- **tid 改由 comment 派生**：m-team 把站点 tid 写在种子文件 `comment` 字段（qBit v5.2.0 / Transmission 列表接口
  原样返回，零额外请求）。`DlTorrent` 加 `comment` 字段；新增 `tags::resolve_tid(comment, tags)`（**纯数字 comment
  优先 → 老 `tid:` 标签兜底**）；四个消费方（assemble/observe/http/monitor）统一改调它；download_one 不再打 `tid:` 标签。
- **向后兼容**：`is_autopt_owned` 保留识别 `tid:`（老标签随种子删除经孤儿清理自然回收）；老种 `parse_tid` 兜底照常。

## 为什么
- 用户：「src:scan 和 adopt 不应有区别，托管了就一视同仁」；「种子文件本身有 tid，确认后把这类标签删了」。
- 减少标签冗余（用户此前也抱怨标签太多）。

## 影响的文件 / 范围
- `crates/core/src/model.rs`（删 SRC 常量、加 resolve_tid、测试）
- `crates/downloader/src/lib.rs`（DlTorrent +comment）、`qbittorrent.rs`/`transmission.rs`（解析 comment + 测试）
- `crates/app/src/orchestrator/mod.rs`（adopt/download_one 去标签、monitor resolve_tid）、`assemble.rs`（torrent_id 改 resolve_tid、filter_tags 去 src、测试）
- `crates/app/src/observe.rs`、`http.rs`（resolve_tid）
- `web/src/pages/Torrents.svelte`（删「来源」facet）

## 注意事项 / 后续
- **最低下载器版本**：依赖列表接口返回 `comment`——qBit ≥ 5.0（本实例 v5.2.0）/ 支持 comment 的 Transmission。老版本
  qBit 列表若无 comment，新种 torrent_id 会空（缓存未命中、官方判定退化到名称后缀），属保守降级非崩溃。
- 老种残留的 `tid:` 标签：comment 为数字时 resolve_tid 优先用 comment、忽略老标签，功能无碍；随种子轮替消失。
  如需即时清理可后续加一次性 strip（仅对 comment 为纯数字的种，安全）——当前未做。
- Transmission 的 comment 可得性待真实环境验证（本仓库 Transmission 路径无真实用户）。
