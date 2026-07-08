# 一级规范：编写新站点适配器（SiteAdapter）

> 多站点扩展契约（spec §9）。新增站点时遵循本文件，并同步产出 `docs/sites/<site>/`。

## 步骤

1. 在 `crates/site/src/<site>.rs` 新建结构体，实现 `SiteAdapter` trait：
   - `id()` 返回站点短标识（如 `"mteam"`）。
   - `search(&SearchQuery)` → `Vec<TorrentView>`。
   - `gen_download(torrent_id)` → `DownloadSource`（URL 或 bytes）。
   - `profile()` → `Option<UserStats>`。
   - **站点专属评分标定（可选，有默认）**——`crates/core` 不含任何站点专属魔力规则，一律经适配器注入（CLAUDE.md §9）：
     - `magic_model()` → `autopt_core::magic::MagicModel`：做种魔力标定（稀缺因子系数/衰减、时间半衰周数、官方溢价、非官方魔力槽容量）。默认 `MagicModel::default()`=m-team；站点按自己公式覆写。`scoring` 各函数都接收 `&MagicModel` 参数，调用方从此方法取。
     - `official_from_name(&str)` → `bool`：接管的已有种无站点 tid 时从种名推断是否「官方组」。默认 `false`；站点按命名规则覆写（m-team：`-mteam`/`-mweb` 后缀）。
     - **折扣字符串解析**属站点专属，写在适配器内部（如 m-team 的 `parse_discount`），**不放 core**；core 只保留通用 `Discount` 枚举与 `is_free()`/`upload_multiplier()`。
2. **归一化契约**：把站点响应映射到统一 `TorrentView`/`UserStats`。
   - 用 `TorrentView::build(...)` 构造，自动算派生字段（`size_gb`/`age_secs`/`free_remaining_secs`…）。
   - **未建模字段一律放进 `site_extra`**（冗余暴露，供 Rhai 使用）；切勿丢弃。
   - 时间统一转 unix 秒，注意站点时区。
3. **限频**：用 `ratelimit::TokenBucket` 保护账号；搜索与下载令牌分别限流；处理 429/退避。
4. **容错解析**：优先用 `serde_json::Value` 导航 + 容错取值，站点改版不致崩。
5. 在 `AppState::rebuild_clients` 中按 `AccountConfig.kind` 找到对应 `SiteTypeConfig.kind` 并装配新适配器。
6. **文档同提交**（CLAUDE.md §6）：新增 `docs/sites/<site>/`（端点/认证/字段映射/限频/坑点）。
7. **测试**（CLAUDE.md §8）：对「响应 fixture → TorrentView」的纯映射写单元测试；网络部分靠真实环境手测。

## 约束

- 适配器**不得**自行持久化运行态（无状态原则 spec §2.1）。
- 字段命名稳定，新增派生字段只增不改名，保证用户 Rhai 脚本向后兼容。
- 凭据只从配置读取（当前 `config.yaml` 明文存储，由数据目录权限保护），**绝不**打印到日志。
