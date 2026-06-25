# 一级规范：编写新站点适配器（SiteAdapter）

> 多站点扩展契约（spec §9）。新增站点时遵循本文件，并同步产出 `docs/sites/<site>.md`。

## 步骤

1. 在 `crates/site/src/<site>.rs` 新建结构体，实现 `SiteAdapter` trait：
   - `id()` 返回站点短标识（如 `"mteam"`）。
   - `search(&SearchQuery)` → `Vec<TorrentView>`。
   - `gen_download(torrent_id)` → `DownloadSource`（URL 或 bytes）。
   - `profile()` → `Option<UserStats>`。
2. **归一化契约**：把站点响应映射到统一 `TorrentView`/`UserStats`。
   - 用 `TorrentView::build(...)` 构造，自动算派生字段（`size_gb`/`age_secs`/`free_remaining_secs`…）。
   - **未建模字段一律放进 `site_extra`**（冗余暴露，供 Rhai 使用）；切勿丢弃。
   - 时间统一转 unix 秒，注意站点时区。
3. **限频**：用 `ratelimit::TokenBucket` 保护账号；搜索与下载令牌分别限流；处理 429/退避。
4. **容错解析**：优先用 `serde_json::Value` 导航 + 容错取值，站点改版不致崩。
5. 在 `AppState::rebuild_clients` 中按 `SiteConfig.kind` 装配新适配器。
6. **文档同提交**（CLAUDE.md §6）：新增 `docs/sites/<site>.md`（端点/认证/字段映射/限频/坑点）。
7. **测试**（CLAUDE.md §8）：对「响应 fixture → TorrentView」的纯映射写单元测试；网络部分靠真实环境手测。

## 约束

- 适配器**不得**自行持久化运行态（无状态原则 spec §2.1）。
- 字段命名稳定，新增派生字段只增不改名，保证用户 Rhai 脚本向后兼容。
- 凭据只从加密配置读取，**绝不**打印到日志。
