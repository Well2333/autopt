//! 出站通知分发循环 + 定期摘要（spec §22）。

use std::time::Duration;

use autopt_notify::{decide, Notification, NotifKind};
use tokio::sync::broadcast::error::RecvError;

use crate::orchestrator::Orchestrator;
use crate::state::AppState;

/// 订阅通知总线并按配置分发到各渠道。
pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        let mut rx = state.notifications.subscribe();
        loop {
            match rx.recv().await {
                Ok(n) => dispatch(&state, &n).await,
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    });
}

async fn dispatch(state: &AppState, n: &Notification) {
    let cfg = state.config.read().await.clone();
    if !cfg.notifications.enabled {
        return;
    }
    let setting = cfg
        .notifications
        .events
        .get(n.kind.id())
        .cloned()
        .unwrap_or_default();
    let notifiers = state.notifiers.read().await.clone();
    if notifiers.is_empty() {
        return;
    }
    let ids: Vec<String> = notifiers.iter().map(|x| x.id().to_string()).collect();
    if let Some((msg, targets)) = decide(n, &setting, &ids) {
        for nf in notifiers.iter() {
            if targets.iter().any(|t| t == nf.id()) {
                if let Err(e) = nf.send(&msg).await {
                    state.log("warn", format!("通知渠道 {} 发送失败: {e}", nf.id()));
                }
            }
        }
    }
}

fn gib(b: u64) -> String {
    format!("{:.2} GiB", b as f64 / 1_073_741_824.0)
}

/// 定期摘要循环。
pub fn spawn_summary(state: AppState) {
    tokio::spawn(async move {
        loop {
            let secs = state
                .config
                .read()
                .await
                .notifications
                .summary_interval_secs
                .max(300);
            tokio::time::sleep(Duration::from_secs(secs)).await;

            let orch = Orchestrator::new(state.clone());
            let managed = orch.assemble_all().await;
            let uploaded: u64 = managed.iter().map(|m| m.uploaded_bytes).sum();

            let sites = state.sites.read().await.clone();
            let (ratio, bonus) = if let Some(s) = sites.first() {
                match s.profile().await {
                    Ok(Some(p)) => (format!("{:.3}", p.ratio), format!("{:.0}", p.bonus)),
                    _ => ("-".into(), "-".into()),
                }
            } else {
                ("-".into(), "-".into())
            };
            let free = {
                let dls = state.downloaders.read().await.clone();
                if let Some(d) = dls.first() {
                    d.free_space(None).await.ok().flatten().map(gib).unwrap_or_else(|| "-".into())
                } else {
                    "-".into()
                }
            };

            let n = Notification::new(NotifKind::Summary, crate::util::now_secs())
                .var("uploaded", gib(uploaded))
                .var("ratio", ratio)
                .var("bonus", bonus)
                .var("managed", managed.len().to_string())
                .var("free", free);
            state.notify(n);
        }
    });
}
