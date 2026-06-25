# autopt MVP Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 端到端可用的 Rust + Svelte 应用：从 m-team 扫描种子→规则筛选→加入 qBittorrent（含接管现有种子）→监控做种→回收(本会话 dry-run)，并配精美、响应式、移动端适配的 WebUI，浏览器验证通过。

**Architecture:** 单一二进制后端（axum + tokio + sqlx/SQLite）暴露 REST + SSE；前端 Svelte+Vite+TS+Tailwind 构建后由 rust-embed 嵌入。无状态/单一事实源：运行态实时查下载器 + 站点 API，仅持久化配置与加密凭据。站点/下载器/存储/规则均为 trait，m-team 与 qBittorrent/Transmission 为实现。

**Tech Stack:** Rust (axum, tokio, sqlx, reqwest, rhai, aes-gcm, rust-embed, serde, anyhow/thiserror, tracing), Svelte 5 + Vite + TypeScript + TailwindCSS。

参考 spec：`docs/superpowers/specs/2026-06-26-autopt-design.md`。

---

## 安全约束（贯穿全程，最高优先）

- **本会话 ReclaimJob 一律 dry-run**：只计算并展示"会删哪些"，绝不调用真实 `delete`。删除真种子的代码路径要有 `reclaim_mode=dry_run` 守卫，默认 dry-run。
- 凭据只从 `secrets/`（gitignore）或环境变量读取，**绝不写入仓库/日志/前端**。
- m-team API **适量调用**：令牌桶限频 + 失败退避；联调时单次小批量搜索即可。
- 接管/加种/打标签是对真实下载器的写操作，但用户已显式授权（1TB、接管全部现有种子）。

---

## 文件结构

```
Cargo.toml                      # workspace
crates/
  core/        # 纯逻辑：模型、规则引擎、评分、准入、归一化（最大化可测）
    src/lib.rs
    src/model.rs        # TorrentView, ManagedView, Discount, UserStats, DownloadSource...
    src/rules/mod.rs    # RuleSet, Condition, Decision, evaluate
    src/rules/rhai_ctx.rs   # 扁平上下文 → rhai Scope
    src/scoring.rs      # value score, 优化目标预设, 回收候选排序
    src/admission.rs    # 磁盘/配额准入计算
    src/scope.rs        # management_scope 判定 (by_tag/by_path/off)
  site/        # SiteAdapter trait + m-team
    src/lib.rs          # trait SiteAdapter, SearchQuery, RawTorrent, Page
    src/mteam.rs        # MTeamAdapter (reqwest, x-api-key, 限频)
    src/ratelimit.rs    # 令牌桶
  downloader/  # Downloader trait + qbit/transmission
    src/lib.rs          # trait Downloader, DlTorrent, AddOpts
    src/qbittorrent.rs
    src/transmission.rs
  app/         # 编排 + HTTP + 持久化 + 嵌入前端 (bin)
    src/main.rs
    src/config/store.rs # sqlx SQLite: 配置 + 加密凭据
    src/config/crypto.rs# aes-gcm + AUTOPT_SECRET
    src/orchestrator/{scan,filter,download,monitor,reclaim,mod}.rs
    src/http/{mod,routes,sse,error}.rs
    src/embed.rs        # rust-embed 前端
web/           # Svelte SPA
  package.json vite.config.ts tailwind.config.ts
  src/lib/api.ts  src/lib/sse.ts  src/lib/types.ts
  src/routes/+ (Dashboard, Torrents, Rules, Config)
  src/lib/components/*
docs/sites/mteam.md
docs/guidelines/site-adapter.md
```

---

## 共享契约（先定，全程一致）

`crates/core/src/model.rs`（所有任务引用同名字段，禁止漂移）：

```rust
pub enum Discount { Normal, Percent50, Percent70, Free, Free2x, Other(String) }

pub struct TorrentView {            // 喂规则引擎，站点态
    pub site_id: String, pub torrent_id: String,
    pub name: String, pub small_descr: String,
    pub size_bytes: u64, pub size_gb: f64,
    pub created_at: i64, pub age_secs: i64,         // unix secs
    pub seeders: u64, pub leechers: u64, pub completed: u64,
    pub seeder_leecher_ratio: f64,
    pub discount: Discount, pub is_free: bool,
    pub free_remaining_secs: i64,                   // <=0 表示无/已过期
    pub category: String, pub labels: Vec<String>, pub topping_level: i64,
    pub site_extra: std::collections::BTreeMap<String, serde_json::Value>,
}

pub struct ManagedView {            // 回收/监控，运行态（实时拼装，不持久化）
    pub site_id: String, pub torrent_id: String, pub info_hash: String,
    pub name: String, pub size_bytes: u64, pub size_gb: f64, pub save_path: String,
    pub state: String,                  // downloading/seeding/...
    pub uploaded_bytes: u64, pub ratio: f64, pub upload_speed: u64,
    pub seeding_secs: i64, pub idle_secs: i64,
    pub min_seed_secs: i64, pub target_ratio: f64, pub hnr_satisfied: bool,
    pub protected: bool,
    pub discount: Discount, pub is_free: bool, pub free_remaining_secs: i64,
    pub seeders: u64, pub leechers: u64,
    pub upload_per_gb: f64,
    pub site_extra: std::collections::BTreeMap<String, serde_json::Value>,
}

pub struct UserStats { pub uploaded: u64, pub downloaded: u64, pub ratio: f64, pub bonus: f64 }
pub enum DownloadSource { Url(String), Bytes(Vec<u8>) }
```

`crates/downloader/src/lib.rs`:

```rust
#[async_trait::async_trait]
pub trait Downloader: Send + Sync {
    fn id(&self) -> &str;
    async fn list(&self, scope: &Scope) -> anyhow::Result<Vec<DlTorrent>>;
    async fn add(&self, src: DownloadSource, opts: &AddOpts) -> anyhow::Result<String>; // info_hash
    async fn add_tags(&self, hashes: &[String], tags: &[String]) -> anyhow::Result<()>;
    async fn delete(&self, hash: &str, delete_files: bool) -> anyhow::Result<()>;
    async fn free_space(&self, path: Option<&str>) -> anyhow::Result<Option<u64>>;
}
pub struct DlTorrent { pub hash:String, pub name:String, pub size:u64, pub save_path:String,
  pub state:String, pub uploaded:u64, pub ratio:f64, pub upspeed:u64, pub seeding_time:i64,
  pub tags:Vec<String>, pub category:String }
pub struct AddOpts { pub save_path:Option<String>, pub category:Option<String>,
  pub tags:Vec<String>, pub paused:bool }
```

`crates/site/src/lib.rs`:

```rust
#[async_trait::async_trait]
pub trait SiteAdapter: Send + Sync {
    fn id(&self) -> &str;
    async fn search(&self, q: &SearchQuery) -> anyhow::Result<Vec<TorrentView>>;
    async fn gen_download(&self, torrent_id: &str) -> anyhow::Result<DownloadSource>;
    async fn profile(&self) -> anyhow::Result<Option<UserStats>>;
}
pub struct SearchQuery { pub keyword:Option<String>, pub mode:Option<String>,
  pub categories:Vec<String>, pub page:u32, pub page_size:u32,
  pub sort_field:Option<String>, pub sort_dir:Option<String> }
```

---

## Milestone 1 — 脚手架与配置持久化

### Task 1.1: Cargo workspace + 健康检查 HTTP
**Files:** Create `Cargo.toml`, `crates/app/Cargo.toml`, `crates/app/src/main.rs`, `crates/core/*`, `crates/site/*`, `crates/downloader/*` 的最小 lib。
- [ ] 写测试：`crates/app` 集成测试启动 axum、GET `/api/health` 返回 `{"status":"ok"}`。
- [ ] 运行验证失败（路由未实现）。
- [ ] 实现：workspace + axum 最小 server + health 路由 + tracing 初始化。
- [ ] `cargo test` 通过；`cargo run` 起服务、`curl /api/health` 200。
- [ ] Commit `feat: cargo workspace + health endpoint`。

### Task 1.2: 配置存储 (SQLite) + 凭据加密
**Files:** `crates/app/src/config/{store.rs,crypto.rs,mod.rs}`。
- [ ] 测试（core/纯逻辑）：`crypto::seal/open` round-trip（AES-GCM，随机 nonce），错误 key 解密失败。
- [ ] 测试：`ConfigStore` 写读站点/下载器/规则/偏好（用临时 sqlite 文件）。
- [ ] 实现：sqlx migrations（表：sites, downloaders, storage_pools, rules, prefs, audit_log）；凭据字段存密文；`AUTOPT_SECRET` 缺省生成 0600 key 文件。
- [ ] 测试通过。Commit。

---

## Milestone 2 — 下载器适配（qBittorrent 先行，真实联调）

### Task 2.1: Downloader trait + Scope 判定（纯逻辑）
**Filesः** `crates/core/src/scope.rs`, `crates/downloader/src/lib.rs`。
- [ ] 测试：`Scope::matches(&DlTorrent)`：by_tag(含 `autopt`)、by_path(前缀)、off(全真)、叠加取交集。
- [ ] 实现 trait + 结构体 + Scope。Commit。

### Task 2.2: qBittorrent 客户端
**Files:** `crates/downloader/src/qbittorrent.rs`。
- [ ] 实现：登录(`/api/v2/auth/login` 拿 SID cookie)、`torrents/info`、`torrents/add`(url/file+category+tags+savepath+paused)、`torrents/addTags`、`torrents/delete(deleteFiles)`、`sync/maindata` or `app/preferences`/`free_space` 取空间。映射 `DlTorrent`（含 `tags`、`seeding_time`、`ratio`、`uploaded`、`upspeed`、`save_path`）。
- [ ] **真实只读验证**（不改数据）：用 `secrets/test-downloader.qbit.toml` 登录、`list` 出全部种子、`free_space`，打印数量与空间。写「待测报告」记录。
- [ ] Commit `feat: qBittorrent downloader client`。

### Task 2.3: Transmission 客户端
**Files:** `crates/downloader/src/transmission.rs`。
- [ ] 实现：RPC（409 + `X-Transmission-Session-Id` 握手）、`torrent-add`、`torrent-get`(uploadedEver/percentDone/labels/downloadDir/secondsSeeding/rateUpload)、`torrent-remove(delete-local-data)`、`free-space`。labels 承载标签。
- [ ] 纯逻辑单测：响应 JSON → `DlTorrent` 映射（用 fixture，无网络）。Commit。

---

## Milestone 3 — m-team 站点适配（真实、限频）

### Task 3.1: 令牌桶限频
**Files:** `crates/site/src/ratelimit.rs`。
- [ ] 测试：令牌桶按速率放行/阻塞（用注入时钟，纯逻辑）。实现。Commit。

### Task 3.2: MTeamAdapter
**Files:** `crates/site/src/mteam.rs`, `docs/sites/mteam.md`。
- [ ] 纯逻辑单测：m-team search 响应 fixture → `TorrentView`（discount/discountEndTime→is_free/free_remaining_secs，size、seeders/leechers、createdDate→age，site_extra 冗余）。
- [ ] 实现：`POST /api/torrent/search`、`/api/torrent/genDlToken`、`/api/member/profile`，`x-api-key` 头，经限频器；归一化映射。
- [ ] **真实最小验证**：单次小 `page_size` 搜索，打印前几条归一化结果 + profile；写 `docs/sites/mteam.md`（端点/字段/坑/限频）。Commit。

---

## Milestone 4 — 规则引擎、评分、准入（纯逻辑，重测）

### Task 4.1: 结构化规则 + Rhai 逃生舱
**Files:** `crates/core/src/rules/{mod.rs,rhai_ctx.rs}`。
- [ ] 测试：结构化 `Condition`(field op value) AND/OR 组合求值；TorrentView 各字段命中；Rhai 表达式 `is_free && size_gb < 30.0 && seeders < 5` 命中；非法脚本报错被捕获、超时/操作数上限生效。
- [ ] 实现：求值器 + `TorrentView/ManagedView → rhai Scope`（扁平全字段 + site_extra）。Commit。

### Task 4.2: 价值评分 + 优化目标 + 回收排序
**Files:** `crates/core/src/scoring.rs`。
- [ ] 测试：`value()` 各分量（上传速率/魔力估算/free/饱和/闲置）；预设 `balanced`(默认)/`max_upload`/`max_bonus` 权重；`value/size_gb` 升序排序；HnR 未达标者排除候选；淘汰粒度 preserve_large/fewest_deletions/min_overshoot 选择。
- [ ] 实现。Commit。

### Task 4.3: 准入计算
**Files:** `crates/core/src/admission.rs`。
- [ ] 测试：`projected_free = available - in_flight`；候选大小 + 预留阈值；capacity_cap(1TB) 约束；空间不足拒绝。实现。Commit。

---

## Milestone 5 — 编排（无状态 Jobs；回收 dry-run）

### Task 5.1: ManagedView 实时拼装 + 接管现有种子
**Files:** `crates/app/src/orchestrator/{mod.rs,monitor.rs}`, 用到 `core::scope`。
- [ ] 测试（纯逻辑）：由 `Vec<DlTorrent>` + 标签/路径元数据 + min_seed 配置 → `Vec<ManagedView>`；`hnr_satisfied` 现算；`adopt_existing`：当无任何 `autopt` 标签时产出"给全部打标签"的指令集；手动接管指令集。
- [ ] 实现拼装 + 接管逻辑（打标签经 `Downloader::add_tags`）。Commit。

### Task 5.2: Scan→Filter→Download 管线
**Files:** `crates/app/src/orchestrator/{scan,filter,download}.rs`。
- [ ] 测试（注入 mock Site/Downloader）：扫描→去重(下载器已有 tid 跳过)→规则→准入→加种(打 autopt/tid 标签)。
- [ ] 实现。Commit。

### Task 5.3: Reclaim（dry-run 守卫）
**Files:** `crates/app/src/orchestrator/reclaim.rs`。
- [ ] 测试：候选评分排序 + 触发器(空间压力/free 到期/饱和/做种满足) + HnR 守卫；`reclaim_mode=dry_run` 时**只产出计划不调 delete**（用 mock 断言 delete 未被调用）；保护标签排除。
- [ ] 实现（默认 dry-run）。Commit。

### Task 5.4: 调度循环
**Files:** `crates/app/src/orchestrator/mod.rs`。
- [ ] tokio interval 周期触发各 job，可配间隔；错误隔离不崩溃。实现 + 起服务冒烟。Commit。

---

## Milestone 6 — HTTP API + SSE

### Task 6.1: REST 路由
**Files:** `crates/app/src/http/{routes,error,mod}.rs`。
- [ ] 端点：`GET /api/dashboard`(profile+空间+计数)、`GET /api/torrents`(实时 ManagedView)、`GET/PUT /api/rules`、`POST /api/rules/dry-run`、`GET/PUT /api/config/*`、`POST /api/downloaders/:id/adopt`(手动接管)、`POST /api/torrents/:hash/protect`、`GET /api/reclaim/preview`(dry-run 结果)。
- [ ] 集成测试（mock 注入）覆盖关键端点。Commit。

### Task 6.2: SSE 实时推送
**Files:** `crates/app/src/http/sse.rs`。
- [ ] `GET /api/events` 推送状态/日志；广播通道。冒烟。Commit。

---

## Milestone 7 — Svelte WebUI（美观 / 响应式 / 移动端）

> 用 frontend-design 技能保证设计质量。深色为主、专业仪表盘风、卡片化、移动端抽屉导航、表格在窄屏转卡片列表、布局分级清晰（主操作/次级信息层次分明）。

### Task 7.1: 前端脚手架
**Files:** `web/` (Svelte5+Vite+TS+Tailwind)。
- [ ] 初始化、Tailwind 配置、`api.ts`/`sse.ts`/`types.ts`、基础布局（顶栏 + 侧栏/移动抽屉 + 响应式容器）。
- [ ] Commit。

### Task 7.2: 仪表盘页
- [ ] 上传/分享率/魔力卡片、空间水位条、在管计数；响应式网格；骨架/空态。Commit。

### Task 7.3: 在管种子页
- [ ] 实时表格（宽屏表格 / 窄屏卡片）、状态徽章、上传贡献、保护/立即删除按钮（删除走确认弹窗，dry-run 标识）。Commit。

### Task 7.4: 规则编辑器 + Rhai 帮助面板
- [ ] 结构化条件编辑 + Rhai 文本域；**字段参考表**（由 `/api/rules/schema` 自动生成）、**使用说明**、**可复制的 AI 提示词模板**、**干跑预览**。Commit。

### Task 7.5: 配置页
- [ ] 站点(Key)、下载器(多实例 + 每个"接管全部现有种子"按钮 + 警告弹窗)、存储池、调度间隔、management_scope(含首次自动接管开关 + 警告)。Commit。

### Task 7.6: 嵌入与构建
**Files:** `crates/app/src/embed.rs`, build 脚本。
- [ ] `web` 构建产物用 rust-embed 嵌入；axum 兜底返回 SPA。`cargo run` 单二进制提供完整 UI。Commit。

---

## Milestone 8 — 集成、真实联调与浏览器验证

### Task 8.1: 真实端到端（安全）
- [ ] 连真实 qBit：登录、列出并**接管全部现有种子**（打 `autopt` 标签，1TB cap）、`free_space`。
- [ ] m-team 单次小搜索 → 规则筛选 → （可选）加 1 个 free 小种到 qBit 验证加种+打标签链路。
- [ ] Reclaim **dry-run** 预览，确认不调真实 delete。
- [ ] 写「待测/已测报告」。

### Task 8.2: 浏览器验证（必须）
- [ ] 用浏览器打开 WebUI，逐页核对：美观、响应式（桌面+移动视口）、布局分级、交互可用；截图留存；按 spec 要求项逐条核验。修复发现的问题直到达标。

### Task 8.3: 文档同步与收尾
- [ ] README（运行/配置/部署/Docker 免挂载下载目录）、`docs/guidelines/site-adapter.md`、changelog。
- [ ] 全量 `cargo test` 通过；`cargo clippy` 干净。

---

## Self-Review（对照 spec）
- 覆盖：站点(M3)、下载器(M2)、规则引擎 C(M4.1)、评分/偏好(M4.2)、准入(M4.3)、无状态/接管(M5.1)、护栏(2.1/scope)、SSE/REST(M6)、WebUI+Rhai 帮助(M7)、多站点抽象(site trait)、分类标签(AddOpts/tags)、安全凭据(M1.2)、Docker 免挂载(README)。
- 安全：回收 dry-run 守卫贯穿 M5.3/M8。
- 类型一致：以「共享契约」节为唯一事实源，各任务引用同名字段。
