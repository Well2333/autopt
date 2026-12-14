//! 区分 tracker 传输故障与种子收益不足。只读抽样，不改 tracker/DNS/下载器设置。
use super::*;
use autopt_downloader::TrackerStatus;

#[derive(Debug, Clone, serde::Serialize)]
pub struct TrackerHealth {
    pub status: TrackerStatus,
    pub checked_at: i64,
    pub sampled: usize,
    pub failed: usize,
    pub query_error: bool,
    #[serde(skip)]
    pub warned_at: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Mutex;

    struct Mock {
        status: Mutex<Option<TrackerStatus>>,
        queries: AtomicUsize,
        fail: std::sync::atomic::AtomicBool,
    }
    #[async_trait]
    impl Downloader for Mock {
        fn id(&self) -> &str {
            "q"
        }
        async fn list(&self) -> anyhow::Result<Vec<DlTorrent>> {
            Ok(vec![])
        }
        async fn add(&self, _: Source, _: &AddOpts) -> anyhow::Result<Option<String>> {
            panic!("health is read only")
        }
        async fn add_tags(&self, _: &[String], _: &[String]) -> anyhow::Result<()> {
            panic!("health is read only")
        }
        async fn remove_tags(&self, _: &[String], _: &[String]) -> anyhow::Result<()> {
            panic!("health is read only")
        }
        async fn delete(&self, _: &str, _: bool) -> anyhow::Result<()> {
            panic!("health is read only")
        }
        async fn free_space(&self, _: Option<&str>) -> anyhow::Result<Option<u64>> {
            Ok(None)
        }
        async fn tracker_status(
            &self,
            _: &str,
            _: &[&str],
        ) -> anyhow::Result<Option<TrackerStatus>> {
            self.queries.fetch_add(1, Ordering::SeqCst);
            if self.fail.load(Ordering::SeqCst) {
                anyhow::bail!("fixture")
            }
            Ok(*self.status.lock().await)
        }
    }
    async fn setup(status: Option<TrackerStatus>) -> (Orchestrator, Mock, Vec<DlTorrent>) {
        let st = AppState::new(
            crate::config::Config::default(),
            crate::obs::ObsStore::default(),
            std::env::temp_dir(),
        )
        .await
        .unwrap();
        let list = (0..5)
            .map(|i| DlTorrent {
                hash: i.to_string(),
                tracker: "https://tracker.m-team.cc/announce".into(),
                tags: vec![tags::ROOT.into()],
                ..Default::default()
            })
            .collect();
        (
            Orchestrator::new(st),
            Mock {
                status: Mutex::new(status),
                queries: AtomicUsize::new(0),
                fail: false.into(),
            },
            list,
        )
    }
    async fn expire(orch: &Orchestrator) {
        orch.state
            .dl_cache
            .update("a", "q", |c| {
                c.tracker_health.as_mut().unwrap().checked_at = 1
            })
            .await;
    }

    #[tokio::test]
    async fn outage_is_bounded_cached_and_isolated_by_downloader_and_account() {
        let (orch, mock, list) = setup(Some(TrackerStatus::DnsError)).await;
        let hosts = &["m-team.cc"];
        let health = orch.tracker_health("a", "q", &mock, &list, hosts).await;
        assert!(health.blocked());
        assert_eq!(health.sampled, 3);
        orch.tracker_health("a", "q", &mock, &list, hosts).await;
        assert_eq!(mock.queries.load(Ordering::SeqCst), 3);
        *mock.status.lock().await = Some(TrackerStatus::Working);
        assert!(!orch
            .tracker_health("a", "other", &mock, &list, hosts)
            .await
            .blocked());
        assert!(!orch
            .tracker_health("other", "q", &mock, &list, hosts)
            .await
            .blocked());
        assert!(orch
            .tracker_health("a", "q", &mock, &list, hosts)
            .await
            .blocked());
        expire(&orch).await;
        assert!(!orch
            .tracker_health("a", "q", &mock, &list, hosts)
            .await
            .blocked());
    }

    #[tokio::test]
    async fn query_failure_does_not_clear_a_confirmed_outage() {
        let (orch, mock, list) = setup(Some(TrackerStatus::NetworkError)).await;
        assert!(orch
            .tracker_health("a", "q", &mock, &list, &["m-team.cc"])
            .await
            .blocked());
        expire(&orch).await;
        mock.fail.store(true, Ordering::SeqCst);
        let h = orch
            .tracker_health("a", "q", &mock, &list, &["m-team.cc"])
            .await;
        assert!(h.blocked() && h.query_error);
        expire(&orch).await;
        mock.fail.store(false, Ordering::SeqCst);
        *mock.status.lock().await = Some(TrackerStatus::Unknown);
        assert!(orch
            .tracker_health("a", "q", &mock, &list, &["m-team.cc"])
            .await
            .blocked());
    }

    #[tokio::test]
    async fn zero_speed_unknown_unsupported_and_foreign_torrents_do_not_prove_failure() {
        let (orch, mock, list) = setup(None).await;
        assert!(!orch
            .tracker_health("a", "q", &mock, &list, &["m-team.cc"])
            .await
            .blocked());
        assert_eq!(mock.queries.load(Ordering::SeqCst), 1);
        *mock.status.lock().await = Some(TrackerStatus::DnsError);
        assert!(!orch
            .tracker_health("a", "foreign", &mock, &list, &["different.invalid"])
            .await
            .blocked());
        assert_eq!(mock.queries.load(Ordering::SeqCst), 1);
        let (orch, mock, list) = setup(Some(TrackerStatus::Working)).await;
        assert!(!orch
            .tracker_health("a", "q", &mock, &list, &["m-team.cc"])
            .await
            .blocked());
    }
}

impl TrackerHealth {
    pub fn blocked(&self) -> bool {
        self.status.unreachable()
    }
}

impl Orchestrator {
    pub(super) async fn tracker_health(
        &self,
        account: &str,
        downloader: &str,
        client: &dyn Downloader,
        list: &[DlTorrent],
        hosts: &[&str],
    ) -> TrackerHealth {
        let now = crate::util::now_secs();
        let ttl = self
            .state
            .config
            .read()
            .await
            .global
            .refresh
            .clamped()
            .t3_secs as i64;
        let cached = self
            .state
            .dl_cache
            .get(account, downloader)
            .await
            .and_then(|c| c.tracker_health);
        if let Some(h) = &cached {
            if now >= h.checked_at && now - h.checked_at < ttl {
                return h.clone();
            }
        }
        let same_site = crate::cache::same_site_hashes(list, hosts);
        let mut sample: Vec<_> = list
            .iter()
            .filter(|t| same_site.contains(&t.hash))
            .collect();
        // 托管种优先；即使尚无托管种，已有同站非托管种也能只读揭示主机故障。
        sample.sort_by_key(|t| (!t.tags.iter().any(|x| x == tags::ROOT), !queue::is_active(t), &t.hash));
        let mut health = TrackerHealth {
            status: TrackerStatus::Unknown,
            checked_at: now,
            sampled: 0,
            failed: 0,
            query_error: false,
            warned_at: cached.as_ref().map(|h| h.warned_at).unwrap_or(0),
        };
        for t in sample.iter().take(3) {
            let result = tokio::time::timeout(
                Duration::from_secs(5),
                client.tracker_status(&t.hash, hosts),
            )
            .await;
            match result {
                Ok(Ok(Some(status))) => {
                    health.sampled += 1;
                    if status == TrackerStatus::Working {
                        health.status = status;
                        break;
                    }
                    if status.unreachable() {
                        health.failed += 1;
                        if health.status != TrackerStatus::DnsError {
                            health.status = status;
                        }
                    }
                }
                Ok(Ok(None)) => break, // 可选能力未实现，保持旧后端/mock 行为。
                _ => health.query_error = true,
            }
        }
        // 已证实故障后，查询失败/announce 等待不能冒充恢复；空下载器则允许重新探测一个新种。
        if health.status == TrackerStatus::Unknown && !sample.is_empty() {
            if let Some(previous) = cached.as_ref().filter(|h| h.blocked()) {
                health.status = previous.status;
            }
        }
        if health.blocked()
            && (cached.as_ref().map(|h| !h.blocked()).unwrap_or(true)
                || now.saturating_sub(health.warned_at) >= 3600)
        {
            let reason = if health.status == TrackerStatus::DnsError {
                "DNS 解析失败"
            } else {
                "网络连接失败"
            };
            let message = format!("账号 {account} 下载器 {downloader} tracker {reason}（抽查 {}，传输失败 {}）：暂停该下载器新增与低收益回收，保留已有任务；修复主机连通性后自动复查恢复，不能靠更换种子解决", health.sampled, health.failed);
            self.state.log("warn", &message);
            self.state.notify(
                Notification::new(NotifKind::Warning, now)
                    .var("scope", format!("{account}·{downloader}"))
                    .var("message", message),
            );
            health.warned_at = now;
        } else if health.status == TrackerStatus::Working
            && cached.as_ref().map(|h| h.blocked()).unwrap_or(false)
        {
            self.state.log("info", format!("账号 {account} 下载器 {downloader} tracker 已恢复，重新开始上传贡献观察并恢复新增"));
        }
        self.state
            .dl_cache
            .update(account, downloader, |c| {
                c.tracker_health = Some(health.clone())
            })
            .await;
        health
    }
}
