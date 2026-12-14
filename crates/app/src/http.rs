//! REST + SSE 接口（v2 以账号为核心）。

use axum::extract::{Path, Query, Request, State};
use axum::http::{header::AUTHORIZATION, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::convert::Infallible;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

use crate::config::{secret_fields, Config};
use crate::orchestrator::Orchestrator;
use crate::state::AppState;
use autopt_notify::{RenderedMessage, Severity};

pub struct AppError(anyhow::Error);
impl From<anyhow::Error> for AppError {
    fn from(e: anyhow::Error) -> Self {
        AppError(e)
    }
}
impl IntoResponse for AppError {
    fn into_response(self) -> axum::response::Response {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": self.0.to_string()})),
        )
            .into_response()
    }
}
type R<T> = Result<T, AppError>;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route(
            "/api/health",
            get(|| async { Json(json!({"status":"ok"})) }),
        )
        .route("/api/dashboard", get(dashboard))
        .route("/api/torrents", get(torrents))
        .route("/api/torrents/:hash/protect", post(protect))
        .route("/api/torrents/:hash/unprotect", post(unprotect))
        .route("/api/torrents/:hash/delete", post(delete_torrent))
        .route("/api/config", get(get_config).put(put_config))
        .route("/api/rules/schema", get(rules_schema))
        .route("/api/rules/recommend", get(rules_recommend))
        .route("/api/rules/dry-run", post(dry_run))
        .route("/api/cron/preview", get(cron_preview))
        .route("/api/scan/run", post(scan_run))
        .route("/api/reclaim/preview", get(reclaim_preview))
        .route("/api/accounts/:aid/downloaders/:did/adopt", post(adopt))
        .route("/api/audit", get(audit))
        .route("/api/meta", get(meta))
        .route("/api/update/check", post(update_check))
        .route("/api/update/apply", post(update_apply))
        .route("/api/notifications/test", post(test_notification))
        .route("/api/notifications/schema", get(notifications_schema))
        .route("/api/notifications/telegram/pair/start", post(pair_start))
        .route(
            "/api/notifications/telegram/pair/status/:sid",
            get(pair_status),
        )
        .route(
            "/api/notifications/telegram/tunnel",
            get(tunnel_status).post(create_tunnel_ep),
        )
        .route("/api/events", get(events))
        // 令牌鉴权：route_layer 仅覆盖上面这些 /api 路由（不含 main.rs 后加的静态资源 fallback，
        // 故登录页/前端能无令牌加载）。/api/health 在中间件内放行。
        .route_layer(middleware::from_fn_with_state(state.clone(), require_auth))
        .with_state(state)
}

/// 令牌鉴权中间件：比对 `Authorization: Bearer <token>`（或 `?token=`，供无法设头的 SSE/EventSource）与
/// 配置里的 `api_token`（常量时间比较）。`/api/health` 放行；token 为空（异常）时放行以免锁死。
async fn require_auth(
    State(st): State<AppState>,
    req: Request,
    next: Next,
) -> axum::response::Response {
    if req.uri().path() == "/api/health" {
        return next.run(req).await;
    }
    let expected = st.config.read().await.global.api_token.clone();
    if expected.is_empty() {
        return next.run(req).await;
    }
    let provided = extract_token(&req);
    if provided
        .as_deref()
        .map(|p| ct_eq(p, &expected))
        .unwrap_or(false)
    {
        next.run(req).await
    } else {
        (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "未授权：缺少或错误的访问令牌"})),
        )
            .into_response()
    }
}

/// 从 `Authorization` 头（`Bearer x` 或裸值）或 `?token=` 查询参数取令牌。
fn extract_token(req: &Request) -> Option<String> {
    if let Some(h) = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        let t = h.strip_prefix("Bearer ").unwrap_or(h).trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    req.uri().query().and_then(|q| {
        q.split('&').find_map(|kv| {
            let mut it = kv.splitn(2, '=');
            (it.next() == Some("token")).then(|| it.next().unwrap_or("").to_string())
        })
    })
}

/// 常量时间字符串比较（避免令牌定时侧信道）。
fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ---------------- dashboard / torrents ----------------

async fn dashboard(State(st): State<AppState>) -> R<Json<Value>> {
    let cfg = st.config.read().await.clone();
    let accounts = st.accounts.read().await;
    let sched = st.schedule.read().await.clone();
    let now = crate::util::now_secs();

    let mut out_accounts = vec![];
    for rt in accounts.iter() {
        let acct_cfg = cfg.account(&rt.id);
        // profile：读后台低频刷新的缓存（不再每次请求实时调站点 profile → 快、且不触发限频）。
        let profile = match st.account_profile.read().await.get(&rt.id) {
            Some((p, seen_at)) => {
                json!({"seen_at":seen_at,"uploaded":p.uploaded,"downloaded":p.downloaded,"ratio":p.ratio,"bonus":p.bonus})
            }
            None => Value::Null,
        };
        // downloaders fill：读下载器分级刷新缓存（free_space + 全量列表），不再每次请求实时查下载器。
        let tracker_hosts = rt.site.tracker_hosts();
        let mut dls = vec![];
        let mut managed = 0usize;
        let mut nonmanaged_same_site = 0usize;
        // 官方/非官方拆分（托管 + 非托管同站）——供仪表盘按站点模板显示。
        let (mut m_off, mut m_reg, mut nm_off, mut nm_reg) = (0usize, 0usize, 0usize, 0usize);
        for d in &rt.downloaders {
            use autopt_core::model::tags;
            let dcfg = acct_cfg.and_then(|a| a.downloader(&d.id));
            let dc = st.dl_cache.get(&rt.id, &d.id).await;
            let free = dc.as_ref().and_then(|c| c.free_space);
            let tracker_idx = match st.dl_cache.tracker_index(&rt.id, &d.id).await {
                Some(idx) => Some(idx),
                None => match dc.as_ref() {
                    Some(c) => Some(
                        st.dl_cache
                            .update_tracker_index(&rt.id, &d.id, &c.full_list, tracker_hosts)
                            .await,
                    ),
                    None => None,
                },
            };
            let (used, cnt) = match (dc.as_ref(), tracker_idx.as_ref()) {
                (Some(c), Some(idx)) => {
                    let mut u = 0u64;
                    let mut cnt = 0usize;
                    for t in &c.full_list {
                        let same_site = idx.same_site.contains(&t.hash);
                        let is_managed = same_site && t.tags.iter().any(|x| x == tags::ROOT);
                        if is_managed {
                            u += t.size;
                            cnt += 1;
                            // 官方判定：有 tid（comment 优先，老种回退 tid: 标签）用站点缓存权威值(team)，否则名称后缀兜底。
                            let official = match tags::resolve_tid(&t.comment, &t.tags) {
                                Some(tid) => match st.dl_cache.get_site(&rt.id, &tid).await {
                                    Some(si) => si.official,
                                    None => rt.site.official_from_name(&t.name),
                                },
                                None => rt.site.official_from_name(&t.name),
                            };
                            if official {
                                m_off += 1;
                            } else {
                                m_reg += 1;
                            }
                        } else if same_site {
                            // 非托管同站（用户自有）：只能靠名称后缀判官方。
                            nonmanaged_same_site += 1;
                            if rt.site.official_from_name(&t.name) {
                                nm_off += 1;
                            } else {
                                nm_reg += 1;
                            }
                        }
                    }
                    (u, cnt)
                }
                _ => (0, 0),
            };
            managed += cnt;
            dls.push(json!({
                "id": d.id, "free": free, "used": used, "count": cnt,
                "capacity_cap": dcfg.and_then(|d| d.capacity_cap),
                "weight": dcfg.map(|d| d.weight).unwrap_or(1.0),
                "reclaim_strategy": dcfg.map(|d| d.reclaim_strategy).unwrap_or_default(),
                "queue": dc.as_ref().and_then(|c| c.queue.clone()),
                "managed_budget": dcfg.map(|d| d.resource_budget(dc.as_ref().filter(|c| !c.queue_error).and_then(|c| c.queue.as_ref()))),
                "managed_budget_source": dcfg.map(|d| if d.max_managed_torrents.is_some() { "manual" } else { "downloader_settings" }),
                "upload_max_idle_secs": dcfg.filter(|d| d.preference == crate::config::DownloaderPreference::UploadOnly).map(|d| d.upload_max_idle_window()),
                "queue_checked_at": dc.as_ref().map(|c| c.queue_at).unwrap_or(0),
                "queue_error": dc.as_ref().map(|c| c.queue_error).unwrap_or(false),
                "tracker_health": dc.as_ref().and_then(|c| c.tracker_health.as_ref()),
                "queue_held": dc.as_ref().map(|c| c.full_list.iter().filter(|t| t.tags.iter().any(|x| x == tags::QUEUE_HELD)).count()).unwrap_or(0),
                // 多档(dashboard_speed_windows_secs)平滑均速数组（字节/秒），与窗口一一对应。无缓存=空。
                "avg_dl": dc.as_ref().map(|c| c.dl_ema_disp.clone()).unwrap_or_default(),
                "avg_up": dc.as_ref().map(|c| c.up_ema_disp.clone()).unwrap_or_default(),
            }));
        }
        let scan = sched
            .get(&format!("{}:scan", rt.id))
            .copied()
            .unwrap_or_default();
        let reclaim = sched
            .get(&format!("{}:reclaim", rt.id))
            .copied()
            .unwrap_or_default();
        // 「浮动自适应」当前档位（开启自动调节时存在）：供 WebUI 实时回显到两个滑条。
        let adaptive = st.adaptive_state.read().await.get(&rt.id).map(|s| {
            json!({
                "kappa": s.kappa,
                "upload_share": s.upload_share,
                "strictness": s.strictness,
                "up_util": s.up_util,
            })
        });
        // 该账号所属站点类型（做种明细模板 + 全站 free 窗口，均**按站点类型**区分）。
        let site_cfg = cfg.site_type(&rt.kind);
        // 「全站 free 窗口」是否生效：由用户设定的时间窗 + 当前时刻决定（**按站点类型**，零额外 API）。
        let free_window = site_cfg
            .map(|s| {
                let fw = s.free_window.clamped();
                json!({"active": fw.active_at(now), "enabled": fw.enabled})
            })
            .unwrap_or_else(|| json!({"active": false, "enabled": false}));
        // 该站点类型的做种明细显示模板（用户可在全局设置里改；不同站点 pattern 不同）。
        let seed_count_template = site_cfg
            .map(|s| s.seed_count_template.clone())
            .unwrap_or_default();
        out_accounts.push(json!({
            "id": rt.id, "kind": rt.kind, "profile": profile,
            "managed_count": managed,
            "nonmanaged_same_site": nonmanaged_same_site,
            "seed_cap": 50,
            "seed_counts": {
                "managed_official": m_off, "managed_regular": m_reg,
                "nonmanaged_official": nm_off, "nonmanaged_regular": nm_reg,
            },
            "seed_count_template": seed_count_template,
            "downloaders": dls,
            "scan": {"last": scan.last, "next": scan.next},
            "reclaim": {"last": reclaim.last, "next": reclaim.next},
            "adaptive": adaptive,
            "free_window": free_window,
        }));
    }
    // 增删计数（内存计数器，本次运行有效）+ 观测样本累计（仅开启观测时 >0）。
    let added_total = st.audit_added();
    let deleted_total = st.audit_deleted();
    let obs_total = st.obs.read().await.count_obs().await;
    // 下载器卡片各档均速的平滑窗口（秒，与 avg_dl/avg_up 一一对应），供 WebUI 显示「近 N 均速」标签。
    let speed_windows_secs = st
        .config
        .read()
        .await
        .global
        .refresh
        .clamped()
        .dashboard_speed_windows_secs;
    Ok(Json(json!({
        "server_now": now,
        "accounts": out_accounts,
        "added_total": added_total,
        "deleted_total": deleted_total,
        "obs_total": obs_total,
        "speed_windows_secs": speed_windows_secs,
    })))
}

async fn torrents(State(st): State<AppState>) -> R<Json<Value>> {
    let orch = Orchestrator::new(st.clone());
    let cfg = st.config.read().await.clone();
    let accounts = st.accounts.read().await;
    let mut out = vec![];
    for rt in accounts.iter() {
        let Some(acct) = cfg.account(&rt.id) else {
            continue;
        };
        let Some(stp) = cfg.site_type(&acct.kind) else {
            continue;
        };
        for d in &rt.downloaders {
            let Some(dcfg) = acct.downloader(&d.id) else {
                continue;
            };
            let views = orch
                .assemble_dl_pub(d.client.as_ref(), acct, dcfg, stp, rt.site.as_ref())
                .await;
            for v in views {
                let detail_url = if v.torrent_id.is_empty() {
                    None
                } else {
                    rt.site.detail_url(&v.torrent_id)
                };
                let mut o = serde_json::to_value(&v).unwrap_or_default();
                if let Some(m) = o.as_object_mut() {
                    m.insert("account_id".into(), json!(rt.id));
                    m.insert("downloader_id".into(), json!(d.id));
                    m.insert("detail_url".into(), json!(detail_url));
                }
                out.push(o);
            }
        }
    }
    Ok(Json(json!(out)))
}

/// 找到持有该 hash 的下载器客户端——**仅匹配 autopt 托管（带 ROOT 标签）的种子**。
/// 硬性安全护栏：手动删除/保护等对外接口绝不能作用于用户自有的非托管种子，
/// 故按 hash 命中后还必须确认其带 autopt 托管标签；非托管种子视同「未找到」。
async fn find_dl_for(
    st: &AppState,
    hash: &str,
) -> Option<std::sync::Arc<dyn autopt_downloader::Downloader>> {
    use autopt_core::model::tags;
    let accounts = st.accounts.read().await;
    for rt in accounts.iter() {
        for d in &rt.downloaders {
            if let Ok(list) = d.client.list().await {
                let idx = st
                    .dl_cache
                    .update_tracker_index(&rt.id, &d.id, &list, rt.site.tracker_hosts())
                    .await;
                let managed_match = list.iter().any(|t| {
                    t.hash.eq_ignore_ascii_case(hash)
                        && idx.same_site.contains(&t.hash)
                        && t.tags.iter().any(|x| x == tags::ROOT)
                });
                if managed_match {
                    return Some(d.client.clone());
                }
            }
        }
    }
    None
}

async fn protect(State(st): State<AppState>, Path(hash): Path<String>) -> R<Json<Value>> {
    if let Some(d) = find_dl_for(&st, &hash).await {
        d.add_tags(&[hash], &[autopt_core::model::tags::PROTECTED.to_string()])
            .await?;
        return Ok(Json(json!({"ok":true})));
    }
    Err(AppError(anyhow::anyhow!("未找到该种子")))
}
async fn unprotect(State(st): State<AppState>, Path(hash): Path<String>) -> R<Json<Value>> {
    if let Some(d) = find_dl_for(&st, &hash).await {
        d.remove_tags(&[hash], &[autopt_core::model::tags::PROTECTED.to_string()])
            .await?;
        return Ok(Json(json!({"ok":true})));
    }
    Err(AppError(anyhow::anyhow!("未找到该种子")))
}
async fn delete_torrent(
    State(st): State<AppState>,
    Path(hash): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> R<Json<Value>> {
    if q.get("confirm").map(|s| s == "true") != Some(true) {
        return Err(AppError(anyhow::anyhow!("需要 confirm=true 确认删除")));
    }
    if let Some(d) = find_dl_for(&st, &hash).await {
        d.delete(&hash, true).await?;
        st.log("warn", format!("已手动删除并移除源文件: {hash}"));
        return Ok(Json(json!({"ok":true})));
    }
    Err(AppError(anyhow::anyhow!("未找到该种子")))
}

// ---------------- config（全量，含 secret 处理）----------------

/// 把配置中的明文 secret 脱敏为 has_* 布尔（明文绝不出 WebUI）。
fn redact(cfg: &Config) -> Value {
    let mut v = serde_json::to_value(cfg).unwrap_or_default();
    if let Some(root) = v.as_object_mut() {
        // 账号 api_key + 下载器 password
        if let Some(accts) = root.get_mut("accounts").and_then(|x| x.as_array_mut()) {
            for a in accts {
                redact_field(a, "api_key", "has_api_key");
                if let Some(dls) = a.get_mut("downloaders").and_then(|x| x.as_array_mut()) {
                    for d in dls {
                        redact_field(d, "password", "has_password");
                    }
                }
            }
        }
        // 全局：api_token + tunnel token + 通知渠道 secrets
        if let Some(g) = root.get_mut("global").and_then(|x| x.as_object_mut()) {
            let has_tok = g
                .get("api_token")
                .and_then(|x| x.as_str())
                .map(|s| !s.is_empty())
                .unwrap_or(false);
            g.remove("api_token");
            g.insert("has_api_token".into(), json!(has_tok));
            if let Some(t) = g.get_mut("tunnel").and_then(|x| x.as_object_mut()) {
                let has = t
                    .get("named_token")
                    .and_then(|x| x.as_str())
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
                t.remove("named_token");
                t.insert("has_named_token".into(), json!(has));
            }
            if let Some(chs) = g
                .get_mut("notifications")
                .and_then(|n| n.get_mut("channels"))
                .and_then(|x| x.as_array_mut())
            {
                for c in chs {
                    let kind = c
                        .get("kind")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    if let Some(settings) = c.get_mut("settings") {
                        for base in secret_fields(&kind) {
                            redact_field(settings, base, &format!("has_{base}"));
                        }
                    }
                }
            }
        }
    }
    v
}

/// 把对象里的明文 secret 字段移除，仅留下 `has_*` 标记其是否已设置。
fn redact_field(obj: &mut Value, field: &str, has: &str) {
    if let Some(o) = obj.as_object_mut() {
        let present = o
            .get(field)
            .and_then(|x| x.as_str())
            .map(|s| !s.is_empty())
            .unwrap_or(false);
        o.remove(field);
        o.insert(has.into(), json!(present));
    }
}

async fn get_config(State(st): State<AppState>) -> R<Json<Value>> {
    let cfg = st.config.read().await.clone();
    let mut v = redact(&cfg);
    if let Some(o) = v.as_object_mut() {
        o.insert(
            "same_ip_warnings".into(),
            json!(crate::config::same_ip_warnings(&cfg)),
        );
    }
    Ok(Json(v))
}

async fn put_config(State(st): State<AppState>, Json(mut incoming): Json<Value>) -> R<Json<Value>> {
    use std::sync::atomic::Ordering;
    let old = st.config.read().await.clone();
    process_secrets(&mut incoming, &old, &st)?;
    let cfg: Config = serde_json::from_value(incoming)
        .map_err(|e| AppError(anyhow::anyhow!("配置解析失败: {e}")))?;
    // 内存配置即时更新（GET/扫描立刻可见）；持久化+重建客户端+日志延后到「5s 内无新写入」才提交一次，
    // 避免快速编辑（滑动条/连续输入）短时间反复重建+刷大量日志。
    *st.config.write().await = cfg;
    let gen = st.config_gen.fetch_add(1, Ordering::SeqCst) + 1;
    let st2 = st.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        // 仅当本代仍是最新（其后无新写入）才真正提交。
        if st2.config_gen.load(Ordering::SeqCst) == gen {
            if let Err(e) = st2.save_config().await {
                st2.log("error", format!("配置持久化失败: {e}"));
                return;
            }
            // 观测开关变化时同步开/关独立观测库（无需重启）。
            if let Err(e) = st2.sync_obs().await {
                st2.log("warn", format!("观测库同步失败: {e}"));
            }
            let _ = st2.rebuild_clients().await;
            st2.rebuild_notifiers().await;
            st2.log("info", "配置已保存");
        }
    });
    Ok(Json(json!({"ok": true})))
}

/// 合并来自 WebUI 的明文 secret：新填了就用新值；留空则保留旧值（按 id 对账）。明文直接存盘。
fn process_secrets(incoming: &mut Value, old: &Config, _st: &AppState) -> anyhow::Result<()> {
    let root = match incoming.as_object_mut() {
        Some(r) => r,
        None => return Ok(()),
    };
    // 账号 + 下载器
    if let Some(accts) = root.get_mut("accounts").and_then(|x| x.as_array_mut()) {
        for a in accts.iter_mut() {
            let aid = a
                .get("id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let old_acct = old.account(&aid);
            keep_secret(a, "api_key", old_acct.map(|x| x.api_key.clone()));
            if let Some(dls) = a.get_mut("downloaders").and_then(|x| x.as_array_mut()) {
                for d in dls.iter_mut() {
                    let did = d
                        .get("id")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    let old_pw = old_acct
                        .and_then(|ac| ac.downloader(&did))
                        .map(|x| x.password.clone());
                    keep_secret(d, "password", old_pw);
                }
            }
        }
    }
    // 全局 api_token + tunnel + 渠道
    if let Some(g) = root.get_mut("global") {
        keep_secret(g, "api_token", Some(old.global.api_token.clone()));
    }
    if let Some(g) = root.get_mut("global").and_then(|x| x.as_object_mut()) {
        if let Some(t) = g.get_mut("tunnel") {
            keep_secret(
                t,
                "named_token",
                Some(old.global.tunnel.named_token.clone()),
            );
        }
        if let Some(chs) = g
            .get_mut("notifications")
            .and_then(|n| n.get_mut("channels"))
            .and_then(|x| x.as_array_mut())
        {
            for c in chs.iter_mut() {
                let cid = c
                    .get("id")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                let kind = c
                    .get("kind")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                let old_set = old
                    .global
                    .notifications
                    .channels
                    .iter()
                    .find(|x| x.id == cid)
                    .map(|x| x.settings.clone());
                if let Some(set) = c.get_mut("settings") {
                    for base in secret_fields(&kind) {
                        let old_val = old_set
                            .as_ref()
                            .and_then(|s| s.get(base))
                            .and_then(|x| x.as_str())
                            .map(String::from);
                        keep_secret(set, base, old_val);
                    }
                }
            }
        }
    }
    Ok(())
}

/// 明文 secret 合并：字段非空=用新值；为空/缺省=回填旧值（无旧值则留空串）。
fn keep_secret(obj: &mut Value, field: &str, old_val: Option<String>) {
    let Some(o) = obj.as_object_mut() else { return };
    let entered = o
        .get(field)
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    if !entered.is_empty() {
        return; // 新值已在位，直接存盘。
    }
    let restored = old_val.filter(|s| !s.is_empty()).unwrap_or_default();
    o.insert(field.into(), json!(restored));
}

// ---------------- rules / scan / reclaim / cron ----------------

async fn rules_schema() -> Json<Value> {
    Json(json!({
        "fields": crate::schema::field_reference(),
        "usage": crate::schema::USAGE,
        "ai_prompt_template": crate::schema::ai_prompt_template(),
    }))
}

#[derive(Deserialize)]
struct DryRunBody {
    account: String,
    #[serde(default)]
    rhai: Option<String>,
    #[serde(default)]
    ruleset: Option<autopt_core::rules::RuleSet>,
}

/// 推荐向导：按上传带宽 + 账号下载器容量，生成「刷上行+刷魔力」两套规则模板。
async fn rules_recommend(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> R<Json<Value>> {
    let cfg = st.config.read().await.clone();
    let aid = q.get("account").cloned().unwrap_or_default();
    let acct = cfg.account(&aid);
    let site_kind = acct.map(|a| a.kind.as_str()).unwrap_or("mteam");

    // 容量上限：合计配置里各下载器 capacity_cap。
    let mut cap_bytes: u64 = 0;
    if let Some(a) = acct {
        for d in &a.downloaders {
            if let Some(cap) = d.capacity_cap {
                cap_bytes += cap;
            }
        }
    }

    // 下载带宽：从下载器实时读取「全局下载限速」合计（决定每轮加种数：加种=要下载，受下行约束；
    // 上行带宽不影响加几个，上行饱和另有独立门控）。未读到则默认估算并标注。
    let mut dl_limit_bps: u64 = 0;
    let mut bandwidth_known = false;
    {
        let accounts = st.accounts.read().await;
        if let Some(rt) = accounts.iter().find(|a| a.id == aid) {
            for d in &rt.downloaders {
                if let Ok(Some(si)) = d.client.speed_info().await {
                    if let Some(lim) = si.dl_limit {
                        dl_limit_bps += lim;
                        bandwidth_known = true;
                    }
                }
            }
            if cap_bytes == 0 {
                for d in &rt.downloaders {
                    if let Ok(Some(free)) = d.client.free_space(None).await {
                        cap_bytes += free;
                    }
                }
            }
        }
    }
    // 字节/秒 → MB/s（字节制 MiB，与 qBit KiB/s 对齐；不做 ×8 比特换算）。
    let download_mbs: u32 = if bandwidth_known && dl_limit_bps > 0 {
        (dl_limit_bps / 1_048_576).max(1) as u32
    } else {
        20
    };

    let capacity_gb = cap_bytes as f64 / 1_073_741_824.0;
    // 严格度：优先 query 参数，否则取账号已存值，再否则 50。
    let strictness = q
        .get("strictness")
        .and_then(|s| s.parse::<u8>().ok())
        .unwrap_or_else(|| acct.map(|a| a.recommend_strictness).unwrap_or(50));
    let rec = crate::recommend::recommend(
        site_kind,
        download_mbs,
        capacity_gb,
        strictness,
        &cfg.global.tuning.clamped(),
    );
    let note = if bandwidth_known {
        format!(
            "{}（下载带宽 {} MB/s，读自下载器限速）",
            rec.note, download_mbs
        )
    } else {
        format!(
            "{}（未在下载器读到下载限速，按 {} MB/s 估算；可在下载器设置全局下载限速以更准）",
            rec.note, download_mbs
        )
    };
    Ok(Json(json!({
        "upload_rules": rec.upload_rules,
        "bonus_rules": rec.bonus_rules,
        "max_add_per_cycle": rec.max_add_per_cycle,
        "note": note,
        "capacity_gb": capacity_gb,
        "download_mbs": download_mbs,
        "bandwidth_known": bandwidth_known,
    })))
}

async fn dry_run(State(st): State<AppState>, Json(b): Json<DryRunBody>) -> R<Json<Value>> {
    use autopt_core::rules::{Combine, Rule, RuleSet};
    let rs = if let Some(rs) = b.ruleset {
        rs
    } else if let Some(expr) = b.rhai {
        RuleSet {
            rules: vec![Rule {
                name: "dry-run".into(),
                conditions: vec![],
                combine: Combine::And,
                rhai: Some(expr),
                enabled: true,
            }],
        }
    } else {
        return Err(AppError(anyhow::anyhow!("需提供 rhai 或 ruleset")));
    };
    let accounts = st.accounts.read().await;
    let Some(rt) = accounts.iter().find(|a| a.id == b.account) else {
        return Err(AppError(anyhow::anyhow!("账号未连接")));
    };
    let q = autopt_site::SearchQuery {
        page: 1,
        page_size: 30,
        ..Default::default()
    };
    let sample = rt.site.search(&q).await.unwrap_or_default();
    let out: Vec<Value> = sample
        .iter()
        .map(|c| {
            let d = rs.evaluate(&serde_json::to_value(c).unwrap_or_default());
            json!({"torrent_id":c.torrent_id,"name":c.name,"size_gb":c.size_gb,
                "is_free":c.is_free,"seeders":c.seeders,"leechers":c.leechers,
                "discount":c.discount,
                "upload_multiplier":c.discount.upload_multiplier(),
                "free_remaining_secs":c.free_remaining_secs,
                "detail_url":rt.site.detail_url(&c.torrent_id),
                "matched":d.matched,"reason":d.reason})
        })
        .collect();
    Ok(Json(json!({"sample": out})))
}

async fn cron_preview(Query(q): Query<HashMap<String, String>>) -> R<Json<Value>> {
    let expr = q.get("expr").cloned().unwrap_or_default();
    if !crate::cronutil::is_valid(&expr) {
        return Ok(Json(json!({"valid": false, "next": []})));
    }
    let mut next = vec![];
    let mut t = crate::util::now_secs();
    for _ in 0..5 {
        match crate::cronutil::next_after(&expr, t) {
            Some(n) => {
                next.push(n);
                t = n;
            }
            None => break,
        }
    }
    Ok(Json(json!({"valid": true, "next": next})))
}

async fn scan_run(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> R<Json<Value>> {
    let orch = Orchestrator::new(st.clone());
    // dry_run=1 → 模拟运行测试：只预览不实际加种/删种；并收集决策日志供弹窗展示详情。
    let dry = matches!(
        q.get("dry_run").map(|s| s.as_str()),
        Some("1") | Some("true")
    );
    let ids: Vec<String> = if let Some(aid) = q.get("account") {
        vec![aid.clone()]
    } else {
        st.accounts
            .read()
            .await
            .iter()
            .map(|a| a.id.clone())
            .collect()
    };
    let mut added = 0;
    let mut report: Vec<Value> = Vec::new();
    for id in &ids {
        if dry {
            let (a, events) = orch.scan_account_dry(id).await?;
            added += a;
            report.extend(
                events
                    .into_iter()
                    .map(|e| json!({"ts": e.ts, "level": e.level, "msg": e.msg})),
            );
        } else {
            // 手动「立即扫描」用 Full 深度：用户主动触发时应看到/收到全量发现面。
            added += orch
                .scan_account(id, false, autopt_core::free_window::ScanDepth::Full)
                .await?;
        }
    }
    Ok(Json(
        json!({"ok": true, "added": added, "dry_run": dry, "report": report}),
    ))
}

async fn reclaim_preview(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> R<Json<Value>> {
    let orch = Orchestrator::new(st.clone());
    if let Some(aid) = q.get("account") {
        orch.reclaim_account(aid, true).await?;
    } else {
        let ids: Vec<String> = st
            .accounts
            .read()
            .await
            .iter()
            .map(|a| a.id.clone())
            .collect();
        for id in ids {
            orch.reclaim_account(&id, true).await?;
        }
    }
    Ok(Json(json!(st.reclaim_preview.read().await.clone())))
}

async fn adopt(
    State(st): State<AppState>,
    Path((aid, did)): Path<(String, String)>,
) -> R<Json<Value>> {
    let orch = Orchestrator::new(st.clone());
    let n = orch.manual_adopt(&aid, &did).await?;
    Ok(Json(json!({"ok": true, "adopted": n})))
}

async fn audit(State(st): State<AppState>) -> R<Json<Value>> {
    Ok(Json(json!(st.recent_audit(100).await)))
}

/// 元信息：版本号、GitHub 链接、更新状态（供 WebUI 展示与更新提示）。
async fn meta(State(st): State<AppState>) -> Json<Value> {
    let status = st.update_status.read().await.clone();
    Json(json!({
        "version": crate::update::current_version(),
        "github_url": format!("https://github.com/{}", crate::update::REPO),
        "update": status,
    }))
}

/// 立即检测更新（手动触发），刷新缓存并返回结果。
async fn update_check(State(st): State<AppState>) -> Json<Value> {
    let s = crate::update::check(&st).await;
    *st.update_status.write().await = s.clone();
    Json(json!(s))
}

/// 一键自更新：下载新版二进制、原地替换、重启。
async fn update_apply(State(st): State<AppState>) -> R<Json<Value>> {
    crate::update::apply(&st).await?;
    Ok(Json(json!({"ok": true})))
}

// ---------------- notifications actions（复用） ----------------

#[derive(Deserialize)]
struct TestBody {
    channel_id: String,
}
async fn test_notification(State(st): State<AppState>, Json(b): Json<TestBody>) -> R<Json<Value>> {
    let notifiers = st.notifiers.read().await.clone();
    let nf = notifiers
        .iter()
        .find(|n| n.id() == b.channel_id)
        .ok_or_else(|| {
            AppError(anyhow::anyhow!(
                "渠道未启用或不存在（请先保存）: {}",
                b.channel_id
            ))
        })?;
    let msg = RenderedMessage {
        kind: "test".into(),
        severity: Severity::Info,
        title: "autopt · 测试通知".into(),
        body: "这是一条来自 autopt 的测试通知，说明该渠道配置正确。".into(),
        vars: Default::default(),
        ts: crate::util::now_secs(),
    };
    nf.send(&msg).await?;
    Ok(Json(json!({"ok": true})))
}

async fn notifications_schema() -> Json<Value> {
    let events: Vec<Value> = autopt_notify::registry()
        .iter()
        .map(|m| {
            json!({"id":m.id,"label":m.label,"desc":m.desc,
            "default_enabled":m.default_enabled,"default_severity":m.default_severity,
            "default_title":m.default_title,"default_body":m.default_body,
            "vars": m.vars.iter().map(|(n,d)| json!({"name":n,"desc":d})).collect::<Vec<_>>()})
        })
        .collect();
    Json(json!({
        "events": events,
        "channel_kinds": [
            {"kind":"telegram","label":"Telegram","fields":["token","chat_ids","api_base"],"secrets":["token"]},
            {"kind":"webhook","label":"通用 Webhook","fields":["url"],"secrets":[]},
            {"kind":"bark","label":"Bark","fields":["base","device_key"],"secrets":[]},
            {"kind":"ntfy","label":"ntfy","fields":["server","topic","token"],"secrets":["token"]},
            {"kind":"smtp","label":"邮件 SMTP","fields":["host","port","username","password","from","to","starttls"],"secrets":["password"]},
        ],
    }))
}

async fn pair_start(State(st): State<AppState>) -> R<Json<Value>> {
    use rand::Rng;
    if crate::telegram::current_telegram_conn(&st).await.is_none() {
        return Err(AppError(anyhow::anyhow!(
            "请先保存含 token 的 Telegram 渠道再配对"
        )));
    }
    let (code, sid) = {
        let mut rng = rand::thread_rng();
        let code = format!("{:06}", rng.gen_range(0..1_000_000));
        let sid: String = (0..12)
            .map(|_| char::from_digit(rng.gen_range(0..16), 16).unwrap())
            .collect();
        (code, sid)
    };
    st.pairing.write().await.insert(
        sid.clone(),
        crate::telegram::PairSession {
            code: code.clone(),
            status: "waiting".into(),
            chat_id: None,
            expires_at: crate::util::now_secs() + crate::telegram::PAIR_TTL_SECS,
        },
    );
    crate::telegram::ensure_listener(&st).await;
    Ok(Json(
        json!({"session_id": sid, "code": code, "expires_in": crate::telegram::PAIR_TTL_SECS}),
    ))
}

async fn pair_status(State(st): State<AppState>, Path(sid): Path<String>) -> R<Json<Value>> {
    let p = st.pairing.read().await;
    let s = p
        .get(&sid)
        .ok_or_else(|| AppError(anyhow::anyhow!("配对会话不存在")))?;
    let status = if s.status == "waiting" && s.expires_at < crate::util::now_secs() {
        "expired"
    } else {
        s.status.as_str()
    };
    Ok(Json(json!({"status": status, "chat_id": s.chat_id})))
}

async fn create_tunnel_ep(State(st): State<AppState>) -> R<Json<Value>> {
    let (url, ttl) = crate::telegram::create_tunnel(&st).await?;
    Ok(Json(json!({"url": url, "ttl_secs": ttl})))
}

async fn tunnel_status(State(st): State<AppState>) -> R<Json<Value>> {
    let g = st.tg_tunnel.lock().await;
    match g.as_ref() {
        Some(t) => Ok(Json(
            json!({"active": true, "url": t.url, "expires_at": t.expires_at}),
        )),
        None => Ok(Json(json!({"active": false}))),
    }
}

async fn events(
    State(st): State<AppState>,
) -> Sse<impl tokio_stream::Stream<Item = Result<SseEvent, Infallible>>> {
    let rx = st.events.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(|r| match r {
        Ok(ev) => Some(Ok(SseEvent::default().json_data(ev).unwrap_or_default())),
        Err(_) => None,
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}
