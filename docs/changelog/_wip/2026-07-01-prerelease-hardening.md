# WIP：发版前全面审核 + 安全/正确性硬化（feat/platform-hardening）

6 子代理并行代码审核（核心经济学 / 编排器 / 站点·下载器 / 存储·安全·HTTP·更新 / WebUI / 文档·发版就绪）
+ build/test/clippy。据审核结果做发版前修复。

## 安全
- **WebUI/API 令牌鉴权**：新增 `global.api_token`，所有 `/api/*`（除 `/api/health`）需带
  `Authorization: Bearer`（或 SSE 的 `?token=`），常量时间比较（`http.rs::require_auth` route_layer，
  不覆盖静态资源 fallback）。令牌空则启动自动生成并写回 `config.yaml`、打印日志；只回 `has_api_token`、
  写入留空回填旧值。前端：`auth.svelte.ts` + `Login.svelte`（401 弹登录、令牌存 localStorage、SSE 带 token）。
- **默认监听 `127.0.0.1`**（原 `0.0.0.0`）+ **去掉 `CorsLayer::permissive()`**：堵住局域网暴露与浏览器 CSRF；
  SSH 转发/cloudflared 走 localhost 不受影响；容器经 Dockerfile 既有 `AUTOPT_ADDR=0.0.0.0` 覆盖。
- **Telegram bot token 不再进日志**：传输错误不再传播含 token 的 reqwest URL（`notify/adapters.rs`）。

## 站点限频（m-team 头号铁律）
- **修复 genDlToken 突发**：`dl_limiter` 由容量 30 改 `TokenBucket::new(1.0,0.5)`（零突发），
  避免 free 窗口一轮上百次放行时前 30 个下载令牌无间隔连发触发限频（`site/mteam.rs`）。

## 编排器正确性（审核发现的 3 个 bug）
- **限速可恢复**：分享率跌破下限时给下载种打 `autopt:throttled` 并限速；比率恢复后解除限速并清标记
  （`set_download_limit(_,0)` 现表示「解除限速」：qbit→0、transmission→`downloadLimited:false`）。
  改为按状态转变动作，避免每轮重复限速/刷屏。**修复付费种永久卡 1B/s**（`orchestrator/mod.rs`、两下载器）。
- **列表失败不再静默当空**：扫描中某下载器 `list()` 失败时**整轮放弃本账号扫描**并告警，避免用量记 0、
  容量护栏失效撑爆磁盘。
- **脱机下载器不再借 0 号槽位**：`bindings`/`evict_cands` 仅纳入运行态已连接的下载器，避免
  `idx_of().unwrap_or(0)` 错借他人账目。

## 自更新完整性
- 替换运行中二进制前校验下载产物（体积 ≥1MB + ELF/PE/Mach-O 魔数），挡住 CDN 错误页/截断包刷砖
  （`update.rs::validate_binary`）。完整 checksum 校验待发布侧提供哈希后再加。

## 经济学（说明，未改）
- `value_per_gb`：磁盘约束下「每 GB 价值」是正确货币，小种 vpg 更高就该留小种——按用户判断保持不变。
  瞬时 upspeed 的「单槽吞吐」诉求由下载器偏好表达，不塞进 vpg。

## 杂项清理
- clippy：修 `scoring.rs` absurd 比较（`FORCE_SEED_IDLE_BPS` 0→4096，`<=` 阈值有意义，魔力保活更稳健）+
  div_ceil / derive(Default) / doc-list 等；库 crate clippy 全清。
- 删未用依赖 `aes-gcm` / `toml`（crypto.rs 已删、配置走 serde_yml）。
- 过时注释「官方 S^1.5/超线性」→「有界 +25%」（`scoring.rs`/`model.rs`）。
- 删遗留 `data/autopt.db`（app 不再打开），首批观测数据抽取为无密钥 CSV 留存；`tuning.rs` 注释指向 config.yaml。

## 规范同步（guideline_changed）
- `docs/guidelines/architecture.md`：§2/§7/§9/§11 从旧「加密 SQLite + master.key」改写为
  「明文 config.yaml + 令牌鉴权 + 观测库可选 + 内存审计」，与实现一致（CLAUDE.md §1/§0.2）。
- `CLAUDE.md`：§0 重写——SP 仅工作期临时方法论，长期规范唯一权威落点 `docs/guidelines/`；
  「完成任务时 / 改 main 前」必须把 SP 内容按类同步进 guidelines（兼容未接入 SP 的 Agent）。
  新增「加载自检」硬性：每段会话首条回复开头独立输出 `核心规范已加载`，缺失＝上下文丢失告警。

## 验证
- `cargo build` 干净；`cargo test --workspace` 179 通过；库 crate clippy 0 警告（app 二进制余少量既有风格告警）。
- 前端 `svelte-check` 0 错、`vite build` 通过。
- 待真机：换装新二进制后用日志/`config.yaml` 里的 `api_token` 登录 WebUI（观测仍默认关）。
