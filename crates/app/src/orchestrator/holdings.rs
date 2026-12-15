use super::*;
use crate::config::DownloaderPreference;
use autopt_core::holdings;

impl Orchestrator {
    /// 复用 monitor 已取的快照；仅上行语义不依赖 Active/Passive 或是否有新候选。
    pub(super) async fn clean_upload_only(
        &self,
        client: &dyn Downloader,
        acct: &AccountConfig,
        dl: &DownloaderConfig,
        st: &SiteTypeConfig,
        site: &dyn autopt_site::SiteAdapter,
        list: &mut Vec<DlTorrent>,
        settings: Option<&autopt_downloader::QueueSettings>,
        speed: Option<&autopt_downloader::SpeedInfo>,
    ) -> anyhow::Result<()> {
        let now = crate::util::now_secs();
        if dl.preference != DownloaderPreference::UploadOnly {
            let mut records = self.state.upload_observations.lock().await;
            let before = records.len();
            records.retain(|(a, d, _), _| a != &acct.id || d != &dl.id);
            let changed = records.len() != before;
            drop(records);
            if changed { self.state.save_upload_observations().await?; }
            return Ok(());
        }
        if self.tracker_health(&acct.id, &dl.id, client, list, site.tracker_hosts()).await.blocked() {
            // 网络故障不是低收益证据。清除该主机的旧时钟，恢复后给足完整观察期，避免硬期限立即误删。
            self.state.upload_observations.lock().await
                .retain(|(a, d, _), _| a != &acct.id || d != &dl.id);
            self.state.save_upload_observations().await?;
            return Ok(());
        }
        let lock = self
            .state
            .queue_locks
            .lock()
            .await
            .entry(dl.url.trim_end_matches('/').to_string())
            .or_default()
            .clone();
        let _guard = lock.lock().await;
        let idx = self
            .state
            .dl_cache
            .update_tracker_index(&acct.id, &dl.id, list, site.tracker_hosts())
            .await;
        let mut views = assemble::assemble(
            list,
            &acct.kind,
            &Self::assemble_params(acct, dl, st, idx.same_site),
            site,
        );
        apply_retention(&mut views, &acct.retention_rules);
        let cached = self.state.dl_cache.get(&acct.id, &dl.id).await;
        let budget = dl.resource_budget(settings);
        let used = views.iter().map(|v| v.size_bytes).fold(0u64, u64::saturating_add);
        let logical_pressure = dl.capacity_cap.filter(|cap| *cap > 0)
            .map(|cap| ((used as f64 / cap as f64 - 0.8) / 0.2).clamp(0.0, 1.0)).unwrap_or(0.0);
        // reserve 取存量中最大的一个种子：物理空间能否容纳一轮替换；旧/失败空间样本不参与压力。
        let reserve = views.iter().map(|v| v.size_bytes).max().unwrap_or(0);
        let physical_pressure = cached.as_ref().filter(|c| c.t2_at > 0 && now.saturating_sub(c.t2_at) <= 300)
            .and_then(|c| c.free_space).filter(|_| reserve > 0)
            .map(|free| (1.0 - free as f64 / reserve as f64).clamp(0.0, 1.0)).unwrap_or(0.0);
        let serving_count = list.iter().filter(|t| matches!(t.state.to_ascii_lowercase().as_str(),
            "uploading" | "stalledup" | "forcedup" | "seeding" | "downloading" | "stalleddl" | "forceddl")).count();
        let pool = budget.active_pool.unwrap_or(serving_count.max(1));
        // 全下载器库存参与拥挤程度，非托管只读，不能因本账号数量少而忽略机器已有负担。
        let queue_load = if budget.active_pool.is_some() { serving_count as f64 / pool.max(1) as f64 } else { 0.0 };
        let up = cached.as_ref().filter(|c| c.t1_at > 0 && now.saturating_sub(c.t1_at) <= 300)
            .map(|c| c.up_ema).unwrap_or_else(|| speed.map(|s| s.up_speed as f64).unwrap_or(0.0));
        let up_limit = speed.and_then(|s| s.up_limit);
        let util = up_limit.filter(|n| *n > 0).map(|n| up / n as f64);
        let policy = holdings::UploadPolicy {
            base_secs: dl.upload_idle_window(), hard_secs: dl.upload_max_idle_window(), probe_secs: dl.upload_probe_window(),
            pressure: holdings::UploadPolicy::pressure(logical_pressure.max(physical_pressure), queue_load,
                budget.limit.map(|n| list.len() as f64 / n.max(1) as f64).unwrap_or(0.0), util),
            fair_share_bps: up_limit.unwrap_or(up.max(0.0) as u64) / pool.max(1) as u64,
        };
        let cadence = crate::cronutil::next_after(acct.monitor_cron(st), now)
            .map(|next| next.saturating_sub(now)).unwrap_or(60);
        let max_gap = (cadence * 2).max(300);
        let mut delete = Vec::new();
        let mut observations = self.state.upload_observations.lock().await;
        let present: HashSet<&str> = views.iter().map(|v| v.info_hash.as_str()).collect();
        observations
            .retain(|(a, d, h), _| a != &acct.id || d != &dl.id || present.contains(h.as_str()));
        let auto_held_hashes: HashSet<&str> = list.iter().filter(|t| t.tags.iter().any(|tag| tag == tags::QUEUE_HELD)).map(|t| t.hash.as_str()).collect();
        for v in &views {
            let key = (acct.id.clone(), dl.id.clone(), v.info_hash.clone());
            let obs = observations.entry(key).or_default();
            obs.observe(v, now, max_gap, &policy);
            let auto_held = auto_held_hashes.contains(v.info_hash.as_str());
            let reason = if holdings::pure_bonus(v) { Some("仅上行：清理纯魔力种") }
                else { obs.retirement(v, now, max_gap, &policy, auto_held) };
            if let Some(reason) = reason {
                if delete.len() < 15 {
                    delete.push((v.clone(), reason));
                }
            }
        }
        drop(observations);
        // 台账持久化失败时停止此批删除，避免无记录清退或重启重置时钟。
        self.state.save_upload_observations().await?;
        // 魔力目的种已经证明有上传：转换为上行持仓，不能在下一次瞬时零速时按纯魔力清掉。
        for v in views
            .iter()
            .filter(|v| v.bonus_intent && !v.upload_intent && v.upload_speed > 0 && !v.protected)
        {
            client
                .add_tags(
                    std::slice::from_ref(&v.info_hash),
                    &[tags::UPLOAD.to_string()],
                )
                .await?;
            client
                .remove_tags(
                    std::slice::from_ref(&v.info_hash),
                    &[tags::BONUS.to_string()],
                )
                .await?;
            if let Some(t) = list.iter_mut().find(|t| t.hash == v.info_hash) {
                t.tags.retain(|t| t != tags::BONUS);
                t.tags.push(tags::UPLOAD.into());
            }
        }
        if !delete.is_empty() {
            self.state.log("info", format!("账号 {} 下载器 {} 仅上行退出评估：计划 {} 个；压力 {:.2}；基础期 {}s / 硬期限 {}s；活动 {} / {}；上行利用率 {}；有效上传门槛 {} bytes/轮换期",
                acct.id, dl.id, delete.len(), policy.pressure, policy.base_secs, policy.hard_secs, serving_count, pool,
                util.map(|u| format!("{:.0}%", u * 100.0)).unwrap_or_else(|| "未知".into()), policy.useful_bytes()));
        }
        let mut deleted = HashSet::new();
        for (v, reason) in delete {
            if let Err(e) = client.delete(&v.info_hash, true).await {
                self.state.log(
                    "error",
                    format!(
                        "账号 {} 下载器 {} 持仓清理失败 {}: {e}",
                        acct.id, dl.id, v.name
                    ),
                );
                continue;
            }
            deleted.insert(v.info_hash.clone());
            self.state.log(
                "warn",
                format!(
                    "账号 {} 下载器 {} 已回收(真删) {}（{reason}）",
                    acct.id, dl.id, v.name
                ),
            );
            self.state
                .audit(
                    "delete",
                    format!("{}:{}:{}:{reason}", acct.id, dl.id, v.torrent_id),
                )
                .await;
            self.state
                .mark_recent(
                    &acct.id,
                    &v.torrent_id,
                    crate::state::RecentKind::EvictDeleted,
                )
                .await;
            self.state.notify(
                Notification::new(NotifKind::TorrentDeleted, now)
                    .var("name", &v.name)
                    .var("reason", reason)
                    .var("size_gb", format!("{:.2}", v.size_gb)),
            );
        }
        if !deleted.is_empty() {
            list.retain(|t| !deleted.contains(&t.hash));
            self.state
                .upload_observations
                .lock()
                .await
                .retain(|(a, d, h), _| a != &acct.id || d != &dl.id || !deleted.contains(h));
            self.state
                .dl_cache
                .update(&acct.id, &dl.id, |c| {
                    c.t3_at = 0;
                    c.t2_at = 0;
                })
                .await;
            self.state.save_upload_observations().await?;
        }
        Ok(())
    }
}
