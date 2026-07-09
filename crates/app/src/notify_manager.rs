//! 出站通知分发循环 + 定期摘要（spec §22）。

use std::time::Duration;

use autopt_notify::{decide, Notification, NotifKind};
use tokio::sync::broadcast::error::RecvError;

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
    if !cfg.global.notifications.enabled {
        return;
    }
    // 未显式配置的事件按注册表的「默认开关」处理（与前端一致），
    // 而非一律视为开启——否则用户没开的子类也会被推送。
    let setting = cfg
        .global
        .notifications
        .events
        .get(n.kind.id())
        .cloned()
        .unwrap_or_else(|| autopt_notify::default_routing(n.kind.id()));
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

/// 定期摘要循环（跨全部账号汇总）。
pub fn spawn_summary(state: AppState) {
    use autopt_core::model::tags;
    tokio::spawn(async move {
        loop {
            // 是否启用定期摘要 = 总开关 && summary 事件开关（默认关）。
            let (enabled, cron) = {
                let cfg = state.config.read().await;
                let notif = &cfg.global.notifications;
                let on = notif.enabled
                    && notif
                        .events
                        .get("summary")
                        .map(|r| r.enabled)
                        .unwrap_or_else(|| autopt_notify::default_routing("summary").enabled);
                (on, notif.summary_cron.clone())
            };
            // 未启用 / cron 非法：低频轮询等待开启，不做昂贵采集，也不推送。
            if !enabled || !crate::cronutil::is_valid(&cron) {
                tokio::time::sleep(Duration::from_secs(300)).await;
                continue;
            }
            // 睡到下一个 cron 触发点（G1）。
            tokio::time::sleep(crate::cronutil::sleep_dur(&cron, crate::util::now_secs(), 21_600)).await;

            let accounts = state.accounts.read().await;
            let mut uploaded = 0u64;
            let mut managed = 0usize;
            let mut free = String::from("-");
            let mut ratio = String::from("-");
            let mut bonus = String::from("-");
            for (ai, rt) in accounts.iter().enumerate() {
                if ai == 0 {
                    if let Ok(Some(p)) = rt.site.profile().await {
                        ratio = format!("{:.3}", p.ratio);
                        bonus = format!("{:.0}", p.bonus);
                    }
                }
                for d in &rt.downloaders {
                    if let Ok(list) = d.client.list().await {
                        for t in &list {
                            if t.tags.iter().any(|x| x == tags::ROOT) {
                                managed += 1;
                                uploaded += t.uploaded;
                            }
                        }
                    }
                    if free == "-" {
                        if let Ok(Some(b)) = d.client.free_space(None).await {
                            free = gib(b);
                        }
                    }
                }
            }
            drop(accounts);

            let n = Notification::new(NotifKind::Summary, crate::util::now_secs())
                .var("uploaded", gib(uploaded))
                .var("ratio", ratio)
                .var("bonus", bonus)
                .var("managed", managed.to_string())
                .var("free", free);
            state.notify(n);
        }
    });
}
