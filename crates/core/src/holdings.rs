//! 持仓资源预算与仅上行生命周期。收益仍用真实 B/h；资源成本只参与策略比较。
use crate::{magic::MagicModel, model::ManagedView, scoring};
use std::collections::{HashMap, HashSet};

fn key(v: &ManagedView) -> String {
    if !v.torrent_id.is_empty() {
        format!("tid:{}:{}", v.site_id, v.torrent_id)
    } else if !v.info_hash.is_empty() {
        format!("hash:{}", v.info_hash.to_ascii_lowercase())
    } else {
        format!("fallback:{}:{}", v.name, v.size_bytes)
    }
}

/// 一次排序即可计算每个副本移除后的真实魔力损失，避免逐种复制并重算整个持仓。
pub fn removal_losses(views: &[ManagedView], m: &MagicModel) -> Vec<f64> {
    let mut unique: HashMap<String, (usize, usize)> = HashMap::new();
    for (i, v) in views.iter().enumerate() {
        let entry = unique.entry(key(v)).or_insert((i, 0));
        entry.1 += 1;
    }
    let mut ranked: Vec<(String, f64)> = unique
        .iter()
        .map(|(k, (i, _))| {
            (
                k.clone(),
                scoring::base_bonus_contribution(&views[*i], m).max(0.0),
            )
        })
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let top: HashSet<&str> = ranked
        .iter()
        .take(m.regular_slot_cap)
        .map(|(k, _)| k.as_str())
        .collect();
    let replacement = ranked
        .get(m.regular_slot_cap)
        .map(|(_, a)| *a)
        .unwrap_or(0.0);
    let before = scoring::magic_breakdown(views, m);
    views
        .iter()
        .map(|v| {
            let k = key(v);
            let (i, count) = unique[&k];
            if count > 1 {
                return 0.0;
            }
            let u = &views[i];
            let a = if top.contains(k.as_str()) {
                (before.base_sum - scoring::base_bonus_contribution(u, m) + replacement).max(0.0)
            } else {
                before.base_sum
            };
            let p = (before.official_inner_sum - scoring::official_bonus_contribution(u, m))
                .max(0.0)
                .sqrt();
            let b = if m.base_saturation_scale > 0.0 {
                m.base_hourly_cap * 2.0 / std::f64::consts::PI
                    * (a / m.base_saturation_scale).atan()
                    * (1.0 + p / 100.0)
            } else {
                0.0
            };
            (before.hourly - b).max(0.0)
        })
        .collect()
}

/// 显式魔力目的才视为纯魔力种。正在上传/双目的/历史接管未知目的均不凭缺标签误删。
pub fn pure_bonus(v: &ManagedView) -> bool {
    let state = v.state.to_ascii_lowercase();
    v.bonus_intent
        && !v.upload_intent
        && v.upload_speed == 0
        && !v.protected
        && v.hnr_satisfied
        && !state.starts_with("checking")
        && !state.starts_with("moving")
}

/// 自动持仓预算：活动池 × 在观察期内能轮换的批次，再受全局连接预算约束。
/// 连接池只是设置推导的保守估计，并非实测 CPU/IO；无有限设置时返回 None。
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct ResourceBudget {
    pub limit: Option<usize>,
    pub active_pool: Option<usize>,
    pub rounds: usize,
}
pub fn resource_budget(queue_pool: Option<usize>, connections: Option<usize>, per_torrent: Option<usize>, idle_secs: i64, probe_secs: i64) -> ResourceBudget {
    let positive = |v: Option<usize>| v.filter(|n| *n > 0);
    let connection_pool = positive(connections).zip(positive(per_torrent))
        .map(|(all, per)| (all / per).max(1));
    let pool = match (positive(queue_pool), connection_pool) {
        (Some(a), Some(b)) => Some(a.min(b)), (a, b) => a.or(b),
    };
    let rounds = ((idle_secs.max(1) as u64).div_ceil(probe_secs.max(1) as u64))
        .min(usize::MAX as u64) as usize;
    let rotated = pool.map(|n| n.saturating_mul(rounds));
    let limit = match (rotated, positive(connections)) {
        (Some(a), Some(b)) => Some(a.min(b)), (a, b) => a.or(b),
    };
    ResourceBudget { limit, active_pool: pool, rounds }
}

/// 只把空间紧张、无槽位且上传不佳、库存超预算视作清退压力；带宽已跑满不因队列忙而激进。
#[derive(Debug, Clone, Copy)]
pub struct UploadPolicy {
    pub base_secs: i64,
    pub hard_secs: i64,
    pub probe_secs: i64,
    pub pressure: f64,
    pub fair_share_bps: u64,
}
impl UploadPolicy {
    pub fn pressure(disk: f64, queue_load: f64, inventory_load: f64, upload_util: Option<f64>) -> f64 {
        let shortage = upload_util.map(|u| (1.0 - u).clamp(0.0, 1.0)).unwrap_or(0.5);
        disk.clamp(0.0, 1.0).max(queue_load.clamp(0.0, 1.0) * shortage)
            .max(((inventory_load - 0.8) / 0.2).clamp(0.0, 1.0) * shortage)
    }
    pub fn soft_window(&self, v: &ManagedView) -> i64 {
        // 已实际贡献上传的种获得最多一倍额外观察时间，仍受无有效上传硬期限约束。
        let credit = if v.size_bytes > 0 { (v.uploaded_bytes as f64 / v.size_bytes as f64).sqrt().min(1.0) } else { 0.0 };
        let seconds = self.base_secs as f64 * (1.0 + credit) / (1.0 + 5.0 * self.pressure.clamp(0.0, 1.0));
        (seconds as i64).max(self.probe_secs).min(self.hard_secs)
    }
    pub fn useful_bytes(&self) -> u64 {
        // 至少 16KiB，或公平上行份额一个轮换周期的 1%。零碎字节不能无限续命。
        (self.fair_share_bps.saturating_mul(self.probe_secs.max(1) as u64) / 100).max(16 * 1024)
    }
}

/// 真实累计上传的持久观察台账。首见只建立基线，不把历史上传/下载活动冒充近期贡献。
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct UploadObservation {
    first_seen: i64,
    last_seen: i64,
    last_useful: i64,
    added_at: i64,
    manual_paused: bool,
    pending_since: i64,
    idle_observed: i64,
    uploaded: u64,
    pending_bytes: u64,
    serving: bool,
}
impl UploadObservation {
    pub fn observe(&mut self, v: &ManagedView, now: i64, max_gap: i64, policy: &UploadPolicy) {
        let serving = matches!(v.state.to_ascii_lowercase().as_str(),
            "uploading" | "stalledup" | "forcedup" | "seeding" | "downloading" | "stalleddl" | "forceddl");
        let auto_held = v.site_extra.get("tags").and_then(serde_json::Value::as_array)
            .map(|tags| tags.iter().any(|t| t.as_str() == Some(crate::tags::QUEUE_HELD))).unwrap_or(false);
        let manual_paused = !auto_held && matches!(v.state.to_ascii_lowercase().as_str(), "pausedup" | "stoppedup" | "pauseddl" | "stoppeddl");
        if (self.manual_paused && !manual_paused) || (v.added_at > 0 && self.added_at > 0 && v.added_at != self.added_at)
            || self.first_seen <= 0 || self.first_seen > now || self.last_seen > now
            || self.last_useful > now || v.uploaded_bytes < self.uploaded {
            *self = Self { first_seen: now, last_useful: now, uploaded: v.uploaded_bytes, ..Default::default() };
        } else {
            let delta = v.uploaded_bytes.saturating_sub(self.uploaded);
            if self.pending_since <= 0 || now.saturating_sub(self.pending_since) > policy.probe_secs {
                self.pending_bytes = 0; self.pending_since = now;
            }
            self.pending_bytes = self.pending_bytes.saturating_add(delta);
            if self.pending_bytes >= policy.useful_bytes() {
                self.last_useful = now;
                self.pending_bytes = 0;
                self.idle_observed = 0;
            } else {
                let dt = now.saturating_sub(self.last_seen);
                if serving && self.serving && dt > 0 && dt <= max_gap {
                    self.idle_observed = self.idle_observed.saturating_add(dt);
                }
            }
        }
        self.manual_paused = manual_paused;
        self.added_at = v.added_at;
        self.uploaded = v.uploaded_bytes;
        self.last_seen = now;
        self.serving = serving;
    }
    pub fn retirement(&self, v: &ManagedView, now: i64, max_gap: i64, policy: &UploadPolicy, auto_held: bool) -> Option<&'static str> {
        let state = v.state.to_ascii_lowercase();
        let schedulable = matches!(state.as_str(), "uploading" | "stalledup" | "forcedup" | "seeding"
            | "downloading" | "stalleddl" | "forceddl" | "queuedup" | "queueddl")
            || (auto_held && matches!(state.as_str(), "pausedup" | "stoppedup" | "pauseddl" | "stoppeddl"));
        // 生命周期与下载完成无关，但保护、H&R、人工暂停、错误/校验/搬移仍不可突破。
        if !schedulable || v.protected || !v.hnr_satisfied || v.upload_speed > 0
            || self.first_seen <= 0 || self.last_seen <= 0 || now < self.last_seen
            || now.saturating_sub(self.last_seen) > max_gap
            || now.saturating_sub(self.first_seen) < policy.probe_secs
 {
            return None;
        }
        if now.saturating_sub(self.last_useful) >= policy.hard_secs {
            Some("仅上行：无有效上传超过硬期限")
        } else if self.idle_observed >= policy.soft_window(v) {
            Some("仅上行：有效上传不足，动态观察期结束")
        } else { None }
    }
}

/// 数量超限优先删单位槽位损失最低的旧种；魔力看整个账号的 B/h，上传看潜力与近期成绩。
/// 官方种没有永生豁免，正上传、新完成、下载中、人工保护及 H&R 仍免于资源清理。
pub fn select_budget_prune(
    managed: &[ManagedView],
    portfolio: &[ManagedView],
    limit: usize,
    upload_only: bool,
    m: &MagicModel,
    cap: usize,
) -> Vec<usize> {
    if limit == 0 || managed.len() <= limit {
        return vec![];
    }
    let mut current = portfolio.to_vec();
    let mut selected = Vec::new();
    for _ in 0..managed.len().saturating_sub(limit).min(cap) {
        let losses = removal_losses(&current, m);
        let loss_by_hash: HashMap<&str, f64> = current
            .iter()
            .zip(losses)
            .map(|(v, loss)| (v.info_hash.as_str(), loss))
            .collect();
        let pick = managed
            .iter()
            .enumerate()
            .filter(|(i, v)| {
                !selected.contains(i) && v.upload_speed == 0 && scoring::reclaim_eligible(v, false)
            })
            .min_by(|(_, a), (_, b)| {
                let value = |v: &ManagedView| {
                    if upload_only && v.bonus_intent && !v.upload_intent {
                        f64::NEG_INFINITY
                    } else if upload_only {
                        scoring::upload_value(v).max(scoring::predicted_upload_value(v))
                    } else {
                        // 有上传目的的种保留相同尺度的上传价值，避免魔力清理伤及上行池。
                        loss_by_hash
                            .get(v.info_hash.as_str())
                            .copied()
                            .unwrap_or(f64::INFINITY)
                            + if v.upload_intent {
                                scoring::upload_value(v).max(scoring::predicted_upload_value(v))
                            } else {
                                0.0
                            }
                    }
                };
                value(a)
                    .total_cmp(&value(b))
                    .then_with(|| a.info_hash.cmp(&b.info_hash))
            })
            .map(|(i, _)| i);
        let Some(i) = pick else {
            break;
        };
        selected.push(i);
        if let Some(pos) = current
            .iter()
            .position(|v| v.info_hash == managed[i].info_hash)
        {
            current.remove(pos);
        }
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::*;
    fn view(hash: &str, size: f64, official: bool) -> ManagedView {
        serde_json::from_value(serde_json::json!({"site_id":"m", "torrent_id":hash, "info_hash":hash,
            "name":hash,"size_bytes":(size*1073741824.0) as u64,"size_gb":size,"save_path":"/fixture", "state":"stalledUP",
            "uploaded_bytes":0,"ratio":1.0,"upload_speed":0,"seeding_secs":100000,"idle_secs":100000,
            "min_seed_secs":0,"target_ratio":0.0,"hnr_satisfied":true,"protected":false,"discount":"normal","is_free":false,
            "free_remaining_secs":0,"seeders":2,"leechers":0,"upload_per_gb":0.0,"official":official,"site_extra":{}})).unwrap()
    }
    #[test]
    fn loss_matches_full_formula_including_top_fifty_replacement_and_duplicates() {
        let m = MagicModel::mteam();
        let mut vs: Vec<_> = (1..80)
            .map(|i| view(&i.to_string(), i as f64, i % 3 == 0))
            .collect();
        vs.push(vs[12].clone());
        for (i, loss) in removal_losses(&vs, &m).iter().enumerate() {
            let mut after = vs.clone();
            after.remove(i);
            let exact = scoring::magic_breakdown(&vs, &m).hourly
                - scoring::magic_breakdown(&after, &m).hourly;
            assert!((exact - loss).abs() < 1e-9, "index {i}");
        }
    }
    #[test]
    fn only_explicit_pure_bonus_can_be_cleared() {
        let mut v = view("x", 1.0, true);
        assert!(!pure_bonus(&v));
        v.bonus_intent = true;
        assert!(pure_bonus(&v));
        v.upload_intent = true;
        assert!(!pure_bonus(&v));
        v.upload_intent = false;
        v.upload_speed = 1;
        assert!(!pure_bonus(&v));
        v.upload_speed = 0;
        v.protected = true;
        assert!(!pure_bonus(&v));
        v.protected = false;
        v.hnr_satisfied = false;
        assert!(!pure_bonus(&v));
    }
    fn policy(pressure: f64) -> UploadPolicy { UploadPolicy { base_secs: 21600, hard_secs: 172800, probe_secs: 900, pressure, fair_share_bps: 10000 } }
    #[test]
    fn settings_derive_budget_without_fixed_inventory_counts() {
        assert_eq!(resource_budget(Some(8), None, Some(40), 21600, 900).limit, Some(192));
        assert_eq!(resource_budget(None, Some(500), Some(100), 21600, 900).limit, Some(120));
        assert_eq!(resource_budget(None, Some(500), None, 21600, 900).limit, Some(500));
        assert_eq!(resource_budget(None, None, Some(40), 21600, 900).limit, None);
        assert_eq!(resource_budget(Some(0), None, None, 21600, 900).limit, None);
    }
    #[test]
    fn pressure_shortens_window_but_saturated_upload_relieves_queue_pressure() {
        let v = view("x", 1.0, false);
        assert_eq!(policy(0.0).soft_window(&v), 21600);
        assert_eq!(policy(1.0).soft_window(&v), 3600);
        assert_eq!(UploadPolicy::pressure(0.0, 1.0, 1.0, Some(1.0)), 0.0);
        assert_eq!(UploadPolicy::pressure(1.0, 0.0, 0.0, Some(1.0)), 1.0);
    }
    #[test]
    fn incomplete_torrents_retire_by_actual_upload_without_completion_guard() {
        let mut v = view("x", 1.0, false); v.state = "stalledDL".into(); v.progress = 0.4; v.seeding_secs = 0;
        let p = policy(1.0); let mut obs = UploadObservation::default();
        for now in (100..=3700).step_by(60) { obs.observe(&v, now, 300, &p); }
        assert!(obs.retirement(&v, 3700, 300, &p, false).is_some());
        v.hnr_satisfied = false;
        assert!(obs.retirement(&v, 3700, 300, &p, false).is_none());
    }
    #[test]
    fn meaningful_upload_resets_clock_but_trickle_does_not() {
        let mut v = view("x", 1.0, false); let p = policy(1.0); let mut obs = UploadObservation::default();
        for now in (100..=3700).step_by(60) { v.uploaded_bytes += 1; obs.observe(&v, now, 300, &p); }
        // 细碎传输只获得一轮短缓冲；不能累计为有效上传或重置长期期限。
        assert_eq!(obs.last_useful, 100);
        v.uploaded_bytes += p.useful_bytes(); obs.observe(&v, 3760, 300, &p);
        assert_eq!(obs.last_useful, 3760);
        assert!(obs.retirement(&v, 3760, 300, &p, false).is_none());
        v.uploaded_bytes = 0; obs.observe(&v, 3820, 300, &p);
        assert_eq!(obs.first_seen, 3820);
    }
    #[test]
    fn queued_stock_expires_across_restart_manual_pause_errors_and_stale_data_do_not() {
        let mut v = view("x", 1.0, false); v.state = "queuedUP".into();
        let p = policy(0.0); let mut obs = UploadObservation::default(); obs.observe(&v, 100, 300, &p);
        let mut restored: UploadObservation = serde_json::from_str(&serde_json::to_string(&obs).unwrap()).unwrap();
        restored.observe(&v, 172900, 300, &p);
        assert_eq!(restored.retirement(&v, 172900, 300, &p, false), Some("仅上行：无有效上传超过硬期限"));
        assert!(restored.retirement(&v, 173900, 300, &p, false).is_none());
        for state in ["pausedUP", "missingFiles", "checkingUP", "moving"] {
            v.state = state.into(); assert!(restored.retirement(&v, 172900, 300, &p, false).is_none());
        }
        v.state = "pausedUP".into(); assert!(restored.retirement(&v, 172900, 300, &p, true).is_some());
        v.state = "queuedUP".into(); v.protected = true; assert!(restored.retirement(&v, 172900, 300, &p, false).is_none());
    }
    #[test]
    fn readded_torrent_manual_resume_and_ancient_trickle_start_fresh_probation() {
        let mut v = view("x", 1.0, false); v.added_at = 50;
        let p = policy(1.0); let mut obs = UploadObservation::default(); obs.observe(&v, 100, 300, &p);
        obs.observe(&v, 172900, 300, &p); assert!(obs.retirement(&v, 172900, 300, &p, false).is_some());
        v.added_at = 172950; obs.observe(&v, 173000, 300, &p);
        assert!(obs.retirement(&v, 173000, 300, &p, false).is_none());
        v.state = "pausedUP".into(); obs.observe(&v, 173060, 300, &p);
        v.state = "stalledUP".into(); obs.observe(&v, 400000, 300, &p);
        assert_eq!(obs.first_seen, 400000);
        v.uploaded_bytes += p.useful_bytes() - 1; obs.observe(&v, 400060, 300, &p);
        v.uploaded_bytes += 2; obs.observe(&v, 401020, 300, &p);
        assert_eq!(obs.last_useful, 400000, "past trickle cannot aggregate forever into a fresh lease");
    }
    #[test]
    fn count_budget_keeps_large_contributors_and_all_safety_guards() {
        let m = MagicModel::mteam();
        let mut vs: Vec<_> = (0..60).map(|i| view(&i.to_string(), 1.0, true)).collect();
        vs.push(view("large", 100.0, true));
        vs[0].protected = true;
        vs[1].hnr_satisfied = false;
        vs[2].seeding_secs = 100;
        vs[3].upload_speed = 1;
        vs[4].progress = 0.5;
        let selected = select_budget_prune(&vs, &vs, 50, false, &m, 15);
        assert_eq!(selected.len(), 11);
        assert!(selected.iter().all(|i| (5..60).contains(i)));
        assert!(select_budget_prune(&vs, &vs, 0, false, &m, 15).is_empty());
    }
    #[test]
    fn upload_budget_does_not_keep_cold_official_for_magic() {
        let mut cold = view("cold", 200.0, true);
        cold.upload_intent = true;
        let mut hot = view("hot", 1.0, false);
        hot.upload_intent = true;
        hot.leechers = 10;
        let vs = vec![cold, hot];
        assert_eq!(
            select_budget_prune(&vs, &vs, 1, true, &MagicModel::mteam(), 15),
            vec![0]
        );
        let mut bonus = view("bonus", 1.0, true); bonus.bonus_intent = true; bonus.leechers = 1000;
        let mut upload = view("upload", 1.0, false); upload.upload_intent = true;
        let vs = vec![bonus, upload];
        assert_eq!(select_budget_prune(&vs, &vs, 1, true, &MagicModel::mteam(), 15), vec![0]);
    }

    #[test]
    fn paused_time_does_not_extend_completion_grace_or_satisfy_hnr() {
        let mut v = view("old-held", 1.0, false);
        v.state = "stoppedUP".into();
        v.seeding_secs = 0;
        v.completed_age_secs = Some(86400);
        assert!(scoring::reclaim_eligible(&v, false));
        v.hnr_satisfied = false;
        assert!(!scoring::reclaim_eligible(&v, false));
        v.hnr_satisfied = true;
        v.completed_age_secs = Some(300);
        assert!(!scoring::reclaim_eligible(&v, false));
        v.completed_age_secs = None;
        assert!(!scoring::reclaim_eligible(&v, false));
    }

    #[test]
    #[ignore = "requires a private local managed snapshot; never contacts live downloaders"]
    fn replay_real_holdings_budget() {
        let path = std::env::var("AUTOPT_HOLDINGS_REPLAY").expect("snapshot path");
        let raw: Vec<serde_json::Value> =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let mut portfolio: Vec<ManagedView> = raw
            .iter()
            .map(|v| serde_json::from_value(v.clone()).unwrap())
            .collect();
        let model = MagicModel::mteam();
        for id in ["upload", "bonus"] {
            let mut managed: Vec<ManagedView> = raw
                .iter()
                .filter(|v| v["downloader_id"] == id)
                .map(|v| serde_json::from_value(v.clone()).unwrap())
                .collect();
            let limit = if id == "upload" {
                resource_budget(Some(8), None, Some(40), 21600, 900).limit.unwrap()
            } else {
                resource_budget(None, Some(500), Some(100), 21600, 900).limit.unwrap()
            };
            let before = scoring::magic_breakdown(&portfolio, &model).hourly;
            let initial = managed.len();
            if id == "upload" {
                let hashes: HashSet<String> = managed
                    .iter()
                    .filter(|v| pure_bonus(v))
                    .map(|v| v.info_hash.clone())
                    .collect();
                managed.retain(|v| !hashes.contains(&v.info_hash));
                portfolio.retain(|v| !hashes.contains(&v.info_hash));
            }
            for _ in 0..100 {
                let chosen = select_budget_prune(
                    &managed,
                    &portfolio,
                    limit,
                    id == "upload",
                    &model,
                    15,
                );
                if chosen.is_empty() {
                    break;
                }
                let hashes: HashSet<_> = chosen
                    .iter()
                    .map(|i| managed[*i].info_hash.clone())
                    .collect();
                managed.retain(|v| !hashes.contains(&v.info_hash));
                portfolio.retain(|v| !hashes.contains(&v.info_hash));
            }
            let after = scoring::magic_breakdown(&portfolio, &model).hourly;
            println!("{id}: {initial} -> {} managed; account estimated B/h {before:.3} -> {after:.3}; unknown ages assumed mature", managed.len());
            if managed.len() > limit {
                assert!(managed
                    .iter()
                    .all(|v| v.upload_speed > 0 || !scoring::reclaim_eligible(v, false)));
            }
        }
    }
}
