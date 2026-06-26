//! REST + SSE 接口（spec §13）。

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::IntoResponse;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::convert::Infallible;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

use crate::config::{DownloaderConfig, NotificationConfig, Prefs, SiteConfig};
use crate::orchestrator::Orchestrator;
use crate::state::AppState;
use autopt_notify::{RenderedMessage, Severity};

/// 统一错误 -> 500。
pub struct AppError(anyhow::Error);
impl From<anyhow::Error> for AppError {
    fn from(e: anyhow::Error) -> Self {
        AppError(e)
    }
}
impl IntoResponse for AppError {
    fn into_response(self) -> axum::response::Response {
        (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": self.0.to_string()}))).into_response()
    }
}
type R<T> = Result<T, AppError>;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/health", get(|| async { Json(json!({"status":"ok"})) }))
        .route("/api/dashboard", get(dashboard))
        .route("/api/torrents", get(torrents))
        .route("/api/torrents/:hash/protect", post(protect))
        .route("/api/torrents/:hash/unprotect", post(unprotect))
        .route("/api/torrents/:hash/delete", post(delete_torrent))
        .route("/api/rules", get(get_rules).put(put_rules))
        .route("/api/rules/schema", get(rules_schema))
        .route("/api/rules/dry-run", post(dry_run))
        .route("/api/reclaim/preview", get(reclaim_preview))
        .route("/api/scan/run", post(scan_run))
        .route("/api/audit", get(audit))
        .route("/api/notifications", get(get_notifications).put(put_notifications))
        .route("/api/notifications/test", post(test_notification))
        .route("/api/notifications/schema", get(notifications_schema))
        .route("/api/notifications/telegram/pair/start", post(pair_start))
        .route("/api/notifications/telegram/pair/status/:sid", get(pair_status))
        .route("/api/config", get(get_config))
        .route("/api/prefs", put(put_prefs))
        .route("/api/network", put(put_network))
        .route("/api/notifications/telegram/tunnel", get(tunnel_status).post(create_tunnel_ep))
        .route("/api/sites", post(upsert_site))
        .route("/api/downloaders", post(upsert_downloader))
        .route("/api/downloaders/:id/adopt", post(adopt))
        .route("/api/events", get(events))
        .with_state(state)
}

async fn dashboard(State(st): State<AppState>) -> R<Json<Value>> {
    let orch = Orchestrator::new(st.clone());
    let managed = orch.assemble_all().await;
    let managed_count = managed.len();
    let used: u64 = managed.iter().map(|m| m.size_bytes).sum();
    let uploaded_total: u64 = managed.iter().map(|m| m.uploaded_bytes).sum();

    // 站点用户统计
    let sites = st.sites.read().await.clone();
    let mut profile = json!(null);
    if let Some(s) = sites.first() {
        if let Ok(Some(p)) = s.profile().await {
            profile = json!({
                "uploaded": p.uploaded, "downloaded": p.downloaded,
                "ratio": p.ratio, "bonus": p.bonus
            });
        }
    }

    // 存储池
    let cfg = st.config.read().await.clone();
    let dls = st.downloaders.read().await.clone();
    let mut pools = vec![];
    for d in dls.iter() {
        let free = d.free_space(None).await.ok().flatten();
        pools.push(json!({
            "name": d.id(),
            "free": free,
            "used_by_autopt": used,
            "capacity_cap": cfg.prefs.capacity_cap,
        }));
    }
    use std::sync::atomic::Ordering;
    Ok(Json(json!({
        "profile": profile,
        "pools": pools,
        "managed_count": managed_count,
        "used_by_autopt": used,
        "uploaded_total": uploaded_total,
        "reclaim_mode": cfg.prefs.reclaim_mode,
        "auto_download": cfg.prefs.auto_download,
        "server_now": crate::util::now_secs(),
        "scan": {
            "last": st.last_scan_at.load(Ordering::Relaxed),
            "next": st.next_scan_at.load(Ordering::Relaxed),
            "interval_secs": cfg.prefs.scan_interval_secs,
        },
        "reclaim": {
            "last": st.last_reclaim_at.load(Ordering::Relaxed),
            "next": st.next_reclaim_at.load(Ordering::Relaxed),
            "interval_secs": cfg.prefs.reclaim_interval_secs,
        },
    })))
}

async fn torrents(State(st): State<AppState>) -> R<Json<Value>> {
    let orch = Orchestrator::new(st.clone());
    let managed = orch.assemble_all().await;
    Ok(Json(json!(managed)))
}

async fn find_downloader_for(
    st: &AppState,
    hash: &str,
) -> Option<std::sync::Arc<dyn autopt_downloader::Downloader>> {
    let dls = st.downloaders.read().await.clone();
    for d in dls.iter() {
        if let Ok(list) = d.list().await {
            if list.iter().any(|t| t.hash.eq_ignore_ascii_case(hash)) {
                return Some(d.clone());
            }
        }
    }
    None
}

async fn protect(State(st): State<AppState>, Path(hash): Path<String>) -> R<Json<Value>> {
    if let Some(d) = find_downloader_for(&st, &hash).await {
        d.add_tags(&[hash.clone()], &[autopt_core::model::tags::PROTECTED.to_string()]).await?;
        st.log("info", format!("已保护 {hash}"));
        return Ok(Json(json!({"ok": true})));
    }
    Err(AppError(anyhow::anyhow!("未找到该种子")))
}

async fn unprotect(State(st): State<AppState>, Path(hash): Path<String>) -> R<Json<Value>> {
    if let Some(d) = find_downloader_for(&st, &hash).await {
        d.remove_tags(&[hash.clone()], &[autopt_core::model::tags::PROTECTED.to_string()]).await?;
        return Ok(Json(json!({"ok": true})));
    }
    Err(AppError(anyhow::anyhow!("未找到该种子")))
}

async fn delete_torrent(
    State(st): State<AppState>,
    Path(hash): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> R<Json<Value>> {
    // 破坏性操作：必须显式 confirm=true。
    if q.get("confirm").map(|s| s == "true") != Some(true) {
        return Err(AppError(anyhow::anyhow!("需要 confirm=true 确认删除")));
    }
    if let Some(d) = find_downloader_for(&st, &hash).await {
        d.delete(&hash, true).await?;
        st.log("warn", format!("已手动删除并移除源文件: {hash}"));
        let _ = st.store.append_audit(crate::util::now_secs(), "manual_delete", &hash).await;
        return Ok(Json(json!({"ok": true})));
    }
    Err(AppError(anyhow::anyhow!("未找到该种子")))
}

async fn get_rules(State(st): State<AppState>) -> R<Json<Value>> {
    let cfg = st.config.read().await.clone();
    Ok(Json(json!({
        "admission_rules": cfg.admission_rules,
        "retention_rules": cfg.retention_rules,
    })))
}

#[derive(Deserialize)]
struct RulesBody {
    admission_rules: autopt_core::rules::RuleSet,
    retention_rules: autopt_core::rules::RuleSet,
}

async fn put_rules(State(st): State<AppState>, Json(b): Json<RulesBody>) -> R<Json<Value>> {
    {
        let mut cfg = st.config.write().await;
        cfg.admission_rules = b.admission_rules;
        cfg.retention_rules = b.retention_rules;
    }
    st.save_config().await?;
    Ok(Json(json!({"ok": true})))
}

async fn rules_schema() -> Json<Value> {
    Json(json!({
        "fields": crate::schema::field_reference(),
        "usage": crate::schema::USAGE,
        "ai_prompt_template": crate::schema::ai_prompt_template(),
    }))
}

#[derive(Deserialize)]
struct DryRunBody {
    #[serde(default)]
    rhai: Option<String>,
    #[serde(default)]
    ruleset: Option<autopt_core::rules::RuleSet>,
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
    // 取一小批样本评估
    let sites = st.sites.read().await.clone();
    let mut out = vec![];
    if let Some(s) = sites.first() {
        let q = autopt_site::SearchQuery { page: 1, page_size: 15, ..Default::default() };
        let sample = s.search(&q).await.unwrap_or_default();
        for c in sample {
            let ctx = serde_json::to_value(&c).unwrap_or_default();
            let d = rs.evaluate(&ctx);
            out.push(json!({
                "torrent_id": c.torrent_id, "name": c.name, "size_gb": c.size_gb,
                "is_free": c.is_free, "seeders": c.seeders, "leechers": c.leechers,
                "matched": d.matched, "reason": d.reason,
            }));
        }
    }
    Ok(Json(json!({"sample": out})))
}

async fn reclaim_preview(State(st): State<AppState>) -> R<Json<Value>> {
    let orch = Orchestrator::new(st.clone());
    orch.reclaim_cycle().await?;
    let preview = st.reclaim_preview.read().await.clone();
    Ok(Json(json!(preview)))
}

async fn scan_run(State(st): State<AppState>) -> R<Json<Value>> {
    let orch = Orchestrator::new(st.clone());
    let added = orch.scan_cycle().await?;
    Ok(Json(json!({"ok": true, "added": added})))
}

async fn audit(State(st): State<AppState>) -> R<Json<Value>> {
    let log = st.store.recent_audit(100).await?;
    Ok(Json(json!(log)))
}

fn redact_channel(ch: &crate::config::ChannelConfig) -> Value {
    let mut s = ch.settings.clone();
    if let Some(obj) = s.as_object_mut() {
        let enc_keys: Vec<String> = obj.keys().filter(|k| k.ends_with("_enc")).cloned().collect();
        for k in enc_keys {
            obj.remove(&k);
            let base = k.trim_end_matches("_enc");
            obj.insert(format!("has_{base}"), json!(true));
        }
    }
    json!({"id": ch.id, "kind": ch.kind, "enabled": ch.enabled, "settings": s})
}

async fn get_notifications(State(st): State<AppState>) -> R<Json<Value>> {
    let nc = st.config.read().await.notifications.clone();
    let channels: Vec<Value> = nc.channels.iter().map(redact_channel).collect();
    Ok(Json(json!({
        "enabled": nc.enabled,
        "channels": channels,
        "events": nc.events,
        "summary_interval_secs": nc.summary_interval_secs,
    })))
}

async fn put_notifications(
    State(st): State<AppState>,
    Json(mut nc): Json<NotificationConfig>,
) -> R<Json<Value>> {
    let old = st.config.read().await.notifications.clone();
    let old_map: HashMap<String, Value> = old
        .channels
        .iter()
        .map(|c| (c.id.clone(), c.settings.clone()))
        .collect();
    for ch in nc.channels.iter_mut() {
        let fields = crate::config::secret_fields(&ch.kind);
        if let Some(obj) = ch.settings.as_object_mut() {
            for base in fields {
                let enc_key = format!("{base}_enc");
                let plain = obj.get(*base).and_then(|v| v.as_str()).map(|s| s.to_string());
                obj.remove(*base);
                match plain {
                    Some(p) if !p.is_empty() => {
                        obj.insert(enc_key, json!(st.crypto.seal(&p)?));
                    }
                    _ => {
                        // 未提供明文：保留旧密文
                        if !obj.contains_key(&enc_key) {
                            if let Some(old_set) = old_map.get(&ch.id) {
                                if let Some(e) = old_set.get(&enc_key) {
                                    obj.insert(enc_key, e.clone());
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    {
        let mut cfg = st.config.write().await;
        cfg.notifications = nc;
    }
    st.save_config().await?;
    st.rebuild_notifiers().await;
    st.log("info", "通知配置已更新");
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct TestBody {
    channel_id: String,
}

async fn test_notification(State(st): State<AppState>, Json(b): Json<TestBody>) -> R<Json<Value>> {
    let notifiers = st.notifiers.read().await.clone();
    let nf = notifiers
        .iter()
        .find(|n| n.id() == b.channel_id)
        .ok_or_else(|| AppError(anyhow::anyhow!("渠道未启用或不存在（请先保存配置）: {}", b.channel_id)))?;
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

async fn pair_start(State(st): State<AppState>) -> R<Json<Value>> {
    use rand::Rng;
    // 需已配置含 token 的 Telegram 渠道
    if crate::telegram::current_telegram_conn(&st).await.is_none() {
        return Err(AppError(anyhow::anyhow!(
            "请先保存含 token 的 Telegram 渠道，再进行配对"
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
    let session = crate::telegram::PairSession {
        code: code.clone(),
        status: "waiting".into(),
        chat_id: None,
        expires_at: crate::util::now_secs() + crate::telegram::PAIR_TTL_SECS,
    };
    st.pairing.write().await.insert(sid.clone(), session);
    crate::telegram::ensure_listener(&st).await;
    st.log("info", "已生成 Telegram 配对验证码，等待用户在 bot 内发送");
    Ok(Json(json!({
        "session_id": sid, "code": code, "expires_in": crate::telegram::PAIR_TTL_SECS
    })))
}

async fn pair_status(State(st): State<AppState>, Path(sid): Path<String>) -> R<Json<Value>> {
    let p = st.pairing.read().await;
    let s = p
        .get(&sid)
        .ok_or_else(|| AppError(anyhow::anyhow!("配对会话不存在或已清理")))?;
    let status = if s.status == "waiting" && s.expires_at < crate::util::now_secs() {
        "expired"
    } else {
        s.status.as_str()
    };
    Ok(Json(json!({ "status": status, "chat_id": s.chat_id })))
}

async fn notifications_schema() -> Json<Value> {
    let events: Vec<Value> = autopt_notify::registry()
        .iter()
        .map(|m| {
            json!({
                "id": m.id, "label": m.label,
                "default_title": m.default_title, "default_body": m.default_body,
                "vars": m.vars.iter().map(|(n,d)| json!({"name":n,"desc":d})).collect::<Vec<_>>(),
            })
        })
        .collect();
    Json(json!({
        "events": events,
        "channel_kinds": [
            {"kind":"telegram","label":"Telegram","fields":["token","chat_ids"],"secrets":["token"]},
            {"kind":"webhook","label":"通用 Webhook","fields":["url"],"secrets":[]},
            {"kind":"bark","label":"Bark","fields":["base","device_key"],"secrets":[]},
            {"kind":"ntfy","label":"ntfy","fields":["server","topic","token"],"secrets":["token"]},
            {"kind":"smtp","label":"邮件 SMTP","fields":["host","port","username","password","from","to","starttls"],"secrets":["password"]},
        ],
    }))
}

async fn get_config(State(st): State<AppState>) -> R<Json<Value>> {
    let cfg = st.config.read().await.clone();
    let sites: Vec<Value> = cfg
        .sites
        .iter()
        .map(|s| json!({"id": s.id, "kind": s.kind, "base": s.base,
            "enabled": s.enabled, "has_key": !s.api_key_enc.is_empty()}))
        .collect();
    let dls: Vec<Value> = cfg
        .downloaders
        .iter()
        .map(|d| json!({"id": d.id, "kind": d.kind, "name": d.name, "url": d.url,
            "username": d.username, "enabled": d.enabled, "has_password": !d.password_enc.is_empty()}))
        .collect();
    Ok(Json(json!({ "sites": sites, "downloaders": dls, "prefs": cfg.prefs, "network": cfg.network })))
}

async fn put_network(
    State(st): State<AppState>,
    Json(net): Json<crate::config::NetworkConfig>,
) -> R<Json<Value>> {
    {
        let mut cfg = st.config.write().await;
        cfg.network = net;
    }
    st.save_config().await?;
    // 代理影响所有客户端，重建之。
    let _ = st.rebuild_clients().await;
    st.rebuild_notifiers().await;
    st.log("info", "网络/代理配置已更新");
    Ok(Json(json!({"ok": true})))
}

async fn create_tunnel_ep(State(st): State<AppState>) -> R<Json<Value>> {
    let (url, ttl) = crate::telegram::create_tunnel(&st).await?;
    Ok(Json(json!({"url": url, "ttl_secs": ttl})))
}

async fn tunnel_status(State(st): State<AppState>) -> R<Json<Value>> {
    let g = st.tg_tunnel.lock().await;
    match g.as_ref() {
        Some(t) => Ok(Json(json!({"active": true, "url": t.url, "expires_at": t.expires_at}))),
        None => Ok(Json(json!({"active": false}))),
    }
}

async fn put_prefs(State(st): State<AppState>, Json(p): Json<Prefs>) -> R<Json<Value>> {
    {
        let mut cfg = st.config.write().await;
        cfg.prefs = p;
    }
    st.save_config().await?;
    st.log("info", "偏好已更新");
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct SiteBody {
    id: String,
    kind: String,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    base: Option<String>,
    #[serde(default = "crate::config_true")]
    enabled: bool,
}

async fn upsert_site(State(st): State<AppState>, Json(b): Json<SiteBody>) -> R<Json<Value>> {
    let enc = match &b.api_key {
        Some(k) if !k.is_empty() => st.crypto.seal(k.trim())?,
        _ => st
            .config
            .read()
            .await
            .sites
            .iter()
            .find(|s| s.id == b.id)
            .map(|s| s.api_key_enc.clone())
            .unwrap_or_default(),
    };
    {
        let mut cfg = st.config.write().await;
        let entry = SiteConfig {
            id: b.id.clone(),
            kind: b.kind,
            api_key_enc: enc,
            base: b.base,
            enabled: b.enabled,
        };
        if let Some(s) = cfg.sites.iter_mut().find(|s| s.id == b.id) {
            *s = entry;
        } else {
            cfg.sites.push(entry);
        }
    }
    st.save_config().await?;
    st.rebuild_clients().await?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct DownloaderBody {
    id: String,
    kind: String,
    name: String,
    url: String,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: Option<String>,
    #[serde(default = "crate::config_true")]
    enabled: bool,
}

async fn upsert_downloader(State(st): State<AppState>, Json(b): Json<DownloaderBody>) -> R<Json<Value>> {
    let enc = match &b.password {
        Some(p) if !p.is_empty() => st.crypto.seal(p)?,
        _ => st
            .config
            .read()
            .await
            .downloaders
            .iter()
            .find(|d| d.id == b.id)
            .map(|d| d.password_enc.clone())
            .unwrap_or_default(),
    };
    {
        let mut cfg = st.config.write().await;
        let entry = DownloaderConfig {
            id: b.id.clone(),
            kind: b.kind,
            name: b.name,
            url: b.url,
            username: b.username,
            password_enc: enc,
            enabled: b.enabled,
        };
        if let Some(d) = cfg.downloaders.iter_mut().find(|d| d.id == b.id) {
            *d = entry;
        } else {
            cfg.downloaders.push(entry);
        }
    }
    st.save_config().await?;
    st.rebuild_clients().await?;
    Ok(Json(json!({"ok": true})))
}

async fn adopt(State(st): State<AppState>, Path(id): Path<String>) -> R<Json<Value>> {
    let orch = Orchestrator::new(st.clone());
    let n = orch.manual_adopt(&id).await?;
    Ok(Json(json!({"ok": true, "adopted": n})))
}

async fn events(State(st): State<AppState>) -> Sse<impl tokio_stream::Stream<Item = Result<SseEvent, Infallible>>> {
    let rx = st.events.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(|r| match r {
        Ok(ev) => Some(Ok(SseEvent::default().json_data(ev).unwrap_or_default())),
        Err(_) => None,
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}
