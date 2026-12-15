use super::*;
use autopt_core::queue::{self, QueueCandidate, QueueLimits, ReservedSlots};
use autopt_downloader::QueueSettings;

pub(super) fn is_active(t: &DlTorrent) -> bool {
    let s = t.state.to_ascii_lowercase();
    !s.is_empty()
        && !["paus", "stop", "queued", "error", "missing", "unknown"]
            .iter()
            .any(|x| s.contains(x))
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use tokio::sync::Mutex;

    struct TestSite;
    #[async_trait]
    impl autopt_site::SiteAdapter for TestSite {
        fn id(&self) -> &str {
            "mteam"
        }
        fn tracker_hosts(&self) -> &'static [&'static str] {
            &["tracker.m-team.cc"]
        }
        async fn search(&self, _: &autopt_site::SearchQuery) -> anyhow::Result<Vec<TorrentView>> {
            Ok(vec![])
        }
        async fn gen_download(&self, _: &str) -> anyhow::Result<DownloadSource> {
            anyhow::bail!("unused")
        }
        async fn profile(&self) -> anyhow::Result<Option<autopt_core::UserStats>> {
            Ok(None)
        }
    }
    struct TestDownloader {
        list: Mutex<Vec<DlTorrent>>,
        calls: Mutex<Vec<String>>,
        fail_pause: bool,
    }
    #[async_trait]
    impl Downloader for TestDownloader {
        fn id(&self) -> &str {
            "q"
        }
        async fn list(&self) -> anyhow::Result<Vec<DlTorrent>> {
            Ok(self.list.lock().await.clone())
        }
        async fn add(&self, _: Source, _: &AddOpts) -> anyhow::Result<Option<String>> {
            anyhow::bail!("unused")
        }
        async fn delete(&self, _: &str, _: bool) -> anyhow::Result<()> {
            panic!("queue must never delete")
        }
        async fn free_space(&self, _: Option<&str>) -> anyhow::Result<Option<u64>> {
            Ok(None)
        }
        async fn add_tags(&self, hashes: &[String], tags: &[String]) -> anyhow::Result<()> {
            for t in self
                .list
                .lock()
                .await
                .iter_mut()
                .filter(|t| hashes.contains(&t.hash))
            {
                for tag in tags {
                    if !t.tags.contains(tag) {
                        t.tags.push(tag.clone());
                    }
                }
            }
            Ok(())
        }
        async fn remove_tags(&self, hashes: &[String], tags: &[String]) -> anyhow::Result<()> {
            for t in self
                .list
                .lock()
                .await
                .iter_mut()
                .filter(|t| hashes.contains(&t.hash))
            {
                t.tags.retain(|tag| !tags.contains(tag));
            }
            Ok(())
        }
        async fn set_force_start(&self, hashes: &[String], value: bool) -> anyhow::Result<()> {
            assert!(!value, "bounded scheduler must not force-start");
            self.calls.lock().await.push(format!("unforce:{hashes:?}"));
            for t in self
                .list
                .lock()
                .await
                .iter_mut()
                .filter(|t| hashes.contains(&t.hash))
            {
                t.state = if t.progress < 1.0 {
                    "queuedDL"
                } else {
                    "queuedUP"
                }
                .into();
            }
            Ok(())
        }
        async fn set_paused(&self, hashes: &[String], paused: bool) -> anyhow::Result<()> {
            if hashes.is_empty() {
                return Ok(());
            }
            self.calls.lock().await.push(format!(
                "{}:{hashes:?}",
                if paused { "hold" } else { "resume" }
            ));
            if paused && self.fail_pause {
                anyhow::bail!("injected stop failure");
            }
            for t in self
                .list
                .lock()
                .await
                .iter_mut()
                .filter(|t| hashes.contains(&t.hash))
            {
                t.state = if paused {
                    if t.progress < 1.0 {
                        "stoppedDL"
                    } else {
                        "stoppedUP"
                    }
                } else if t.progress < 1.0 {
                    "queuedDL"
                } else {
                    "queuedUP"
                }
                .into();
            }
            Ok(())
        }
    }
    fn torrent(hash: &str, state: &str, up: u64) -> DlTorrent {
        DlTorrent {
            hash: hash.into(),
            state: state.into(),
            progress: 1.0,
            size: 10 * 1073741824,
            tracker: "https://tracker.m-team.cc/announce".into(),
            upspeed: up,
            tags: vec![tags::ROOT.into(), tags::site("mteam")],
            ..Default::default()
        }
    }
    async fn setup() -> (
        Orchestrator,
        AccountConfig,
        DownloaderConfig,
        SiteTypeConfig,
    ) {
        let cfg = crate::config::Config::default();
        let st = cfg.site_types[0].clone();
        let state = AppState::new(cfg, crate::obs::ObsStore::default(), std::env::temp_dir())
            .await
            .unwrap();
        let acct = serde_json::from_value(serde_json::json!({"id":"acct","kind":"mteam"})).unwrap();
        let dl=serde_json::from_value(serde_json::json!({"id":"q","kind":"qbittorrent","url":"http://localhost","preference":"prefer_upload"})).unwrap();
        (Orchestrator::new(state), acct, dl, st)
    }
    fn settings() -> QueueSettings {
        QueueSettings {
            enabled: true,
            max_downloads: Some(1),
            max_uploads: Some(2),
            max_active: Some(3),
            ignore_slow: false,
            max_connections: None,
            max_connections_per_torrent: None,
        }
    }
    #[tokio::test]
    async fn bounded_queue_unforces_own_jobs_preserves_foreign_manual_and_recovers_when_disabled() {
        let (orch, acct, dl, st) = setup().await;
        let mut hot = torrent("hot", "forcedUP", 1024 * 1024);
        hot.tags.push(tags::FORCED.into());
        let cold = torrent("cold", "uploading", 0);
        let mut downloading = torrent("download", "forcedDL", 0);
        downloading.progress = 0.8;
        downloading.tags.push(tags::DLFORCE.into());
        let mut external = torrent("external", "uploading", 100);
        external.tags.clear();
        let manual = torrent("manual", "stoppedUP", 0);
        let mut foreign = torrent("foreign", "forcedUP", 0);
        foreign.tracker = "https://other.example/announce".into();
        let client = TestDownloader {
            list: Mutex::new(vec![hot, cold, downloading, external, manual, foreign]),
            calls: Mutex::new(vec![]),
            fail_pause: false,
        };
        // foreign 强制任务固定预留；external 普通任务仍由原生队列仲裁，不会消灭候选池。
        orch.reconcile_queue(&client, &acct, &dl, &st, &TestSite, Some(&settings()))
            .await
            .unwrap();
        let list = client.list().await.unwrap();
        let cold = list.iter().find(|t| t.hash == "cold").unwrap();
        assert_eq!(cold.state, "stoppedUP");
        assert!(cold.tags.contains(&tags::QUEUE_HELD.into()));
        assert_eq!(list.iter().find(|t| t.hash == "hot").unwrap().state, "queuedUP");
        assert_eq!(list.iter().find(|t| t.hash == "external").unwrap().state, "uploading");
        assert_eq!(
            list.iter().find(|t| t.hash == "foreign").unwrap().state,
            "forcedUP"
        );
        assert_eq!(
            list.iter().find(|t| t.hash == "manual").unwrap().state,
            "stoppedUP"
        );
        assert!(client.calls.lock().await[0].starts_with("unforce:"));
        let mut disabled = settings();
        disabled.enabled = false;
        orch.reconcile_queue(&client, &acct, &dl, &st, &TestSite, Some(&disabled))
            .await
            .unwrap();
        let list = client.list().await.unwrap();
        assert_eq!(
            list.iter().find(|t| t.hash == "cold").unwrap().state,
            "queuedUP"
        );
        assert_eq!(
            list.iter().find(|t| t.hash == "manual").unwrap().state,
            "stoppedUP"
        );
        assert!(!list
            .iter()
            .any(|t| t.tags.contains(&tags::QUEUE_HELD.into())));
    }
    #[tokio::test]
    async fn idle_native_external_slots_do_not_starve_all_managed_candidates() {
        let (orch, acct, dl, st) = setup().await;
        let mut list: Vec<_> = (0..8).map(|i| {
            let mut t = torrent(&format!("external-{i}"), "stalledUP", 0);
            t.tags.clear();
            t
        }).collect();
        for i in 0..10 {
            let mut t = torrent(&format!("managed-{i}"), "stoppedUP", 0);
            t.tags.push(tags::QUEUE_HELD.into());
            t.leechers = 20;
            t.seeders = 5;
            list.push(t);
        }
        let client = TestDownloader { list: Mutex::new(list), calls: Mutex::new(vec![]), fail_pause: false };
        let q = QueueSettings { max_uploads: Some(8), max_active: Some(10), ..settings() };
        orch.reconcile_queue(&client, &acct, &dl, &st, &TestSite, Some(&q)).await.unwrap();
        let list = client.list().await.unwrap();
        assert_eq!(list.iter().filter(|t| t.hash.starts_with("managed-") && t.state == "queuedUP").count(), 8);
        assert_eq!(list.iter().filter(|t| t.hash.starts_with("managed-") && t.tags.iter().any(|x| x == tags::QUEUE_HELD)).count(), 2);
        assert!(list.iter().filter(|t| t.hash.starts_with("external-")).all(|t| t.state == "stalledUP" && t.tags.is_empty()));
        let calls = client.calls.lock().await.len();
        orch.reconcile_queue(&client, &acct, &dl, &st, &TestSite, Some(&q)).await.unwrap();
        assert_eq!(client.calls.lock().await.len(), calls, "原生排队不得引发无意义暂停/恢复");
        // 强制任务例外：它们不受原生上限计数，必须预留，绝不能再释放 8 个候选。
        for t in client.list.lock().await.iter_mut().filter(|t| t.hash.starts_with("external-")) {
            t.state = "forcedUP".into();
        }
        orch.reconcile_queue(&client, &acct, &dl, &st, &TestSite, Some(&q)).await.unwrap();
        assert!(client.list.lock().await.iter().filter(|t| t.hash.starts_with("managed-")).all(|t| t.state == "stoppedUP"));
    }

    #[tokio::test]
    async fn stop_failure_never_resumes_another_job_and_next_pass_retries_owned_hold() {
        let (orch, acct, dl, st) = setup().await;
        let mut desired = torrent("hot", "stoppedUP", 1024 * 1024);
        desired.tags.push(tags::QUEUE_HELD.into());
        let cold = torrent("cold", "uploading", 0);
        let mut paid = torrent("paid", "stoppedDL", 0);
        paid.progress = 0.5;
        paid.tags
            .extend([tags::QUEUE_HELD.into(), tags::THROTTLED.into()]);
        let mut q = settings();
        q.max_uploads = Some(1);
        let mut client = TestDownloader {
            list: Mutex::new(vec![desired, cold, paid]),
            calls: Mutex::new(vec![]),
            fail_pause: true,
        };
        assert!(orch
            .reconcile_queue(&client, &acct, &dl, &st, &TestSite, Some(&q))
            .await
            .is_err());
        assert!(!client
            .calls
            .lock()
            .await
            .iter()
            .any(|c| c.starts_with("resume:")));
        client.fail_pause = false;
        orch.reconcile_queue(&client, &acct, &dl, &st, &TestSite, Some(&q))
            .await
            .unwrap();
        let list = client.list().await.unwrap();
        assert_eq!(
            list.iter().find(|t| t.hash == "cold").unwrap().state,
            "stoppedUP"
        );
        assert_eq!(
            list.iter().find(|t| t.hash == "hot").unwrap().state,
            "queuedUP"
        );
        assert_eq!(
            list.iter().find(|t| t.hash == "paid").unwrap().state,
            "stoppedDL"
        );
    }

    #[tokio::test]
    #[ignore = "需设置 AUTOPT_QUEUE_REPLAY_DIR 指向脱敏运行快照；只操作内存模拟下载器"]
    async fn replay_local_downloader_snapshot_without_live_writes() {
        let dir = std::env::var("AUTOPT_QUEUE_REPLAY_DIR").unwrap();
        let snapshot: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(std::path::Path::new(&dir).join("upload-snapshot.json"))
                .unwrap(),
        )
        .unwrap();
        let q = autopt_downloader::qbittorrent::parse_queue_settings(&snapshot["prefs"]).unwrap();
        let list: Vec<_> = snapshot["torrents"]
            .as_array()
            .unwrap()
            .iter()
            .map(autopt_downloader::qbittorrent::map_torrent)
            .collect();
        let before = list.len();
        let client = TestDownloader {
            list: Mutex::new(list),
            calls: Mutex::new(vec![]),
            fail_pause: false,
        };
        let (orch, acct, dl, st) = setup().await;
        orch.reconcile_queue(&client, &acct, &dl, &st, &TestSite, Some(&q))
            .await
            .unwrap();
        let after = client.list().await.unwrap();
        assert_eq!(after.len(), before, "调度不得删除种子");
        let active = after.iter().filter(|t| is_active(t)).count();
        let downloading = after
            .iter()
            .filter(|t| is_active(t) && t.progress < 1.0)
            .count();
        let uploading = active - downloading;
        assert!(active <= q.max_active.unwrap());
        assert!(downloading <= q.max_downloads.unwrap());
        assert!(uploading <= q.max_uploads.unwrap());
        let writes_before = client.calls.lock().await.len();
        orch.reconcile_queue(&client, &acct, &dl, &st, &TestSite, Some(&q))
            .await
            .unwrap();
        let writes_after = client.calls.lock().await.len();
        println!("快照重放：总种子 {before}，活动下载 {downloading}，活动做种 {uploading}，总活动 {active}；第二轮新增队列操作 {}",writes_after-writes_before);
        assert_eq!(writes_before, writes_after, "同一数据重复调度不应切换");
    }

    #[tokio::test]
    async fn protected_active_seed_reserves_a_slot_and_held_partial_stays_reclaim_protected() {
        let (orch, acct, dl, st) = setup().await;
        let mut protected = torrent("protected", "uploading", 1);
        protected.tags.push(tags::PROTECTED.into());
        let original_tags = protected.tags.clone();
        let cold = torrent("cold", "uploading", 0);
        let client = TestDownloader {
            list: Mutex::new(vec![protected, cold]),
            calls: Mutex::new(vec![]),
            fail_pause: false,
        };
        let mut q = settings();
        q.max_uploads = Some(1);
        q.max_active = Some(1);
        orch.reconcile_queue(&client, &acct, &dl, &st, &TestSite, Some(&q))
            .await
            .unwrap();
        let list = client.list().await.unwrap();
        let protected = list.iter().find(|t| t.hash == "protected").unwrap();
        assert_eq!(protected.state, "uploading");
        assert_eq!(protected.tags, original_tags);
        let mut partial = torrent("partial", "stoppedDL", 0);
        partial.progress = 0.5;
        partial.tags.push(tags::QUEUE_HELD.into());
        let params =
            Orchestrator::assemble_params(&acct, &dl, &st, HashSet::from(["partial".to_string()]));
        let v = assemble::assemble(&[partial.clone()], &acct.kind, &params, &TestSite).remove(0);
        assert!(has_download_commitment(&partial));
        assert!(!v.download_halted);
        assert!(
            !scoring::reclaim_eligible(&v, false),
            "槽位等待不得导致已下半成品被删"
        );
        partial.tags.push(tags::THROTTLED.into());
        let v = assemble::assemble(&[partial.clone()], &acct.kind, &params, &TestSite).remove(0);
        assert!(!has_download_commitment(&partial));
        assert!(v.download_halted, "付费/到期安全停载仍可交原策略止损");
    }
}

pub(super) fn can_schedule(t: &DlTorrent) -> bool {
    let s = t.state.to_ascii_lowercase();
    if s.is_empty()
        || ["error", "missing", "check", "moving", "alloc", "unknown"]
            .iter()
            .any(|x| s.contains(x))
    {
        return false;
    }
    // 手工停止与手工强制启动均不接管。
    let own_force = t
        .tags
        .iter()
        .any(|x| x == tags::FORCED || x == tags::DLFORCE);
    if s.starts_with("forced") && !own_force {
        return false;
    }
    !(s.contains("paus") || s.contains("stop")) || t.tags.iter().any(|x| x == tags::QUEUE_HELD)
}

impl Orchestrator {
    pub(super) async fn read_queue_settings(
        &self,
        account: &str,
        dl: &str,
        client: &dyn Downloader,
    ) -> anyhow::Result<Option<QueueSettings>> {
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
        if let Some(cache) = self.state.dl_cache.get(account, dl).await {
            if !cache.queue_error && cache.queue_at > 0 && now - cache.queue_at < ttl {
                return Ok(cache.queue);
            }
        }
        let result = client.queue_settings().await;
        self.state
            .dl_cache
            .update(account, dl, |c| {
                c.queue_error = result.is_err();
                if let Ok(q) = &result {
                    c.queue = q.clone();
                    c.queue_at = now;
                }
            })
            .await;
        result
    }

    pub(super) async fn reconcile_queue(
        &self,
        client: &dyn Downloader,
        acct: &AccountConfig,
        dl: &DownloaderConfig,
        st: &SiteTypeConfig,
        site: &dyn autopt_site::SiteAdapter,
        settings: Option<&QueueSettings>,
    ) -> anyhow::Result<()> {
        let Some(settings) = settings else {
            return Ok(());
        };
        let lock = self
            .state
            .queue_locks
            .lock()
            .await
            .entry(dl.url.trim_end_matches('/').to_string())
            .or_default()
            .clone();
        let _guard = lock.lock().await;
        // 生命周期可能已删种/改折扣/限速，必须重读；不得按旧快照恢复已停载的付费种。
        let list = client.list().await?;
        let idx = self
            .state
            .dl_cache
            .update_tracker_index(&acct.id, &dl.id, &list, site.tracker_hosts())
            .await;
        let params = Self::assemble_params(acct, dl, st, idx.same_site.clone());
        let mut views = assemble::assemble(&list, &acct.kind, &params, site);
        let controlled: HashSet<String> = views.iter().map(|v| v.info_hash.clone()).collect();
        if !settings.enabled {
            let held: Vec<String> = list
                .iter()
                .filter(|t| {
                    controlled.contains(t.hash.as_str())
                        && t.tags.iter().any(|x| x == tags::QUEUE_HELD)
                        && !t.tags.iter().any(|x| x == tags::THROTTLED)
                        && can_schedule(t)
                })
                .map(|t| t.hash.clone())
                .collect();
            client.set_paused(&held, false).await?;
            if !held.is_empty() {
                client
                    .remove_tags(&held, &[tags::QUEUE_HELD.to_string()])
                    .await?;
                self.state
                    .dl_cache
                    .update(&acct.id, &dl.id, |c| c.t3_at = 0)
                    .await;
            }
            return Ok(());
        }
        let now = crate::util::now_secs();
        let max_age = self
            .state
            .config
            .read()
            .await
            .global
            .refresh
            .clamped()
            .site_secs as i64;
        for v in &mut views {
            if let Some(si) = self.state.dl_cache.get_site(&acct.id, &v.torrent_id).await {
                apply_site_info(v, &si, now, max_age);
            }
            if let Some(t) = list.iter().find(|t| t.hash == v.info_hash) {
                // 折扣至少使用监控刚写回的下载器标签；不能把免费队列候选当成付费。
                if let Some(rate) = tags::parse_dlrate(&t.tags) {
                    v.is_free = tags::dlrate_is_free(rate);
                    if rate.starts_with("dlrate_2xfree") {
                        v.discount = autopt_core::Discount::Free2x;
                    } else if v.is_free {
                        v.discount = autopt_core::Discount::Free;
                    }
                    if let Some(end) = tags::dlrate_expiry(rate) {
                        v.free_remaining_secs = end.saturating_sub(now).max(0);
                    }
                }
            }
        }
        apply_retention(&mut views, &acct.retention_rules);
        let candidates: Vec<QueueCandidate<'_>> = views
            .iter()
            .filter_map(|v| {
                let t = list.iter().find(|t| t.hash == v.info_hash)?;
                if v.protected
                    || !can_schedule(t)
                    || (t.progress < 1.0 && t.tags.iter().any(|x| x == tags::THROTTLED))
                {
                    return None;
                }
                Some(QueueCandidate {
                    view: v,
                    downloading: t.progress < 1.0,
                    // 原生 queued 也是上一轮准许的候选，不能因本轮未抢到活动槽丢掉稳定裕量。
                    active: is_active(t) || t.state.to_ascii_lowercase().contains("queued"),
                    download_speed: t.dlspeed,
                    has_source: v.seeders > 0 || t.availability >= 1.0 || t.dlspeed > 0,
                    completion_bonus: if t.tags.iter().any(|x| x == tags::PARTIAL) {
                        0.0
                    } else {
                        let mut completed = v.clone();
                        completed.magic_eligible = true;
                        scoring::estimate_bonus_rate(&completed, &site.magic_model())
                    },
                })
            })
            .collect();
        let movable: HashSet<&str> = candidates
            .iter()
            .map(|c| c.view.info_hash.as_str())
            .collect();
        let mut reserved = ReservedSlots::default();
        let mut native_contenders = 0usize;
        for t in list
            .iter()
            .filter(|t| !movable.contains(t.hash.as_str()) && is_active(t))
        {
            let state = t.state.to_ascii_lowercase();
            // 普通非托管任务由原生队列计数、排序及轮转；它们当前占槽不等于永久占槽。
            // 若把它们全部预留并暂停所有在管种，原生队列就再也看不到这些高需求候选。
            // 手工强制会绕过原生计数；保护/校验等不可抢占任务仍先扣减预算。
            let fixed = controlled.contains(t.hash.as_str())
                || t.tags.iter().any(|x| x == tags::PROTECTED)
                || state.starts_with("forced")
                || ["check", "moving", "alloc"].iter().any(|x| state.contains(x));
            if !fixed {
                native_contenders += 1;
                continue;
            }
            reserved.active += 1;
            if t.progress < 1.0 {
                reserved.downloads += 1;
            } else {
                reserved.uploads += 1;
            }
        }
        let mut read_only = assemble::nonmanaged_same_site_views(&list, &acct.kind, &params, site);
        read_only.retain(|v| list.iter().any(|t| t.hash == v.info_hash && is_active(t)));
        read_only.extend(
            views
                .iter()
                .filter(|v| {
                    !movable.contains(v.info_hash.as_str())
                        && list.iter().any(|t| t.hash == v.info_hash && is_active(t))
                })
                .cloned(),
        );
        // 魔力是账号收益，其他下载器正在做种的持仓也参与候选的边际收益比较。
        for other in acct.downloaders.iter().filter(|d| d.id != dl.id) {
            if let Some(cache) = self.state.dl_cache.get(&acct.id, &other.id).await {
                if let Some(index) = self.state.dl_cache.tracker_index(&acct.id, &other.id).await {
                    let p = Self::assemble_params(acct, other, st, index.same_site);
                    let mut vs = assemble::assemble(&cache.full_list, &acct.kind, &p, site);
                    vs.extend(assemble::nonmanaged_same_site_views(
                        &cache.full_list,
                        &acct.kind,
                        &p,
                        site,
                    ));
                    vs.retain(|v| {
                        cache
                            .full_list
                            .iter()
                            .any(|t| t.hash == v.info_hash && is_active(t))
                    });
                    for v in &mut vs {
                        if let Some(si) =
                            self.state.dl_cache.get_site(&acct.id, &v.torrent_id).await
                        {
                            apply_site_info(v, &si, now, max_age);
                        }
                    }
                    read_only.extend(vs);
                }
            }
        }
        let share = dl.preference.queue_upload_share(acct.upload_share());
        let plan = queue::plan(
            &candidates,
            QueueLimits {
                downloads: settings.max_downloads,
                uploads: settings.max_uploads,
                active: settings.max_active,
            },
            reserved,
            share,
            &read_only,
            &site.magic_model(),
            (now.max(0) / dl.upload_probe_window()) as usize,
        );
        let desired: HashSet<&str> = plan
            .downloads
            .iter()
            .chain(&plan.uploads)
            .map(String::as_str)
            .collect();
        let to_hold: Vec<String> = candidates
            .iter()
            .filter(|c| !desired.contains(c.view.info_hash.as_str()))
            .filter(|c| {
                list.iter().any(|t| {
                    t.hash == c.view.info_hash
                        && (!t.tags.iter().any(|x| x == tags::QUEUE_HELD)
                            || !(t.state.to_ascii_lowercase().contains("paus")
                                || t.state.to_ascii_lowercase().contains("stop")))
                })
            })
            .map(|c| c.view.info_hash.clone())
            .collect();
        let to_resume: Vec<String> = list
            .iter()
            .filter(|t| {
                desired.contains(t.hash.as_str()) && t.tags.iter().any(|x| x == tags::QUEUE_HELD)
            })
            .map(|t| t.hash.clone())
            .collect();
        let own_forced: Vec<String> = list
            .iter()
            .filter(|t| {
                controlled.contains(t.hash.as_str())
                    && t.tags
                        .iter()
                        .any(|x| x == tags::DLFORCE || x == tags::FORCED)
            })
            .map(|t| t.hash.clone())
            .collect();
        // 先收缩，再恢复。任何写入失败都中止，绝不把「预计已暂停」当作已释放槽位。
        if !own_forced.is_empty() {
            client.set_force_start(&own_forced, false).await?;
            client
                .remove_tags(
                    &own_forced,
                    &[tags::DLFORCE.to_string(), tags::FORCED.to_string()],
                )
                .await?;
            if dl.force_seed_upload_limit_bps > 0 {
                for t in list.iter().filter(|t| {
                    own_forced.contains(&t.hash) && t.tags.iter().any(|x| x == tags::FORCED)
                }) {
                    client.set_upload_limit(&t.hash, 0).await?;
                }
            }
        }
        if !to_hold.is_empty() {
            client
                .add_tags(&to_hold, &[tags::QUEUE_HELD.to_string()])
                .await?;
            client.set_paused(&to_hold, true).await?;
        }
        if !to_resume.is_empty() {
            client.set_paused(&to_resume, false).await?;
            client
                .remove_tags(&to_resume, &[tags::QUEUE_HELD.to_string()])
                .await?;
        }
        if !to_hold.is_empty() || !to_resume.is_empty() || !own_forced.is_empty() {
            self.state
                .dl_cache
                .update(&acct.id, &dl.id, |c| c.t3_at = 0)
                .await;
            self.state.log("info", format!("账号 {} 下载器 {} 队列候选：下载 {} / 做种 {}；暂存 +{}、恢复 {}、撤销强制 {}（固定预留 {}，外部原生竞争 {}）",
                acct.id, dl.id, plan.downloads.len(), plan.uploads.len(), to_hold.len(), to_resume.len(), own_forced.len(), reserved.active, native_contenders));
        }
        Ok(())
    }
}
