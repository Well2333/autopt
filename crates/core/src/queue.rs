//! 下载器队列内的纯逻辑择优。不删除种子，不突破下载器活动上限。
use crate::{magic::MagicModel, model::ManagedView, scoring};

#[derive(Debug, Clone, Copy, Default)]
pub struct QueueLimits {
    pub downloads: Option<usize>,
    pub uploads: Option<usize>,
    pub active: Option<usize>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ReservedSlots {
    pub downloads: usize,
    pub uploads: usize,
    /// 包括检查、移动等不可抢占任务，及手工强制/非托管任务。
    pub active: usize,
}

pub struct QueueCandidate<'a> {
    pub view: &'a ManagedView,
    pub downloading: bool,
    pub active: bool,
    pub download_speed: u64,
    /// 未完成普通种在完成后的魔力潜力；永久 partial 为零。
    pub completion_bonus: f64,
    pub has_source: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct QueuePlan {
    pub downloads: Vec<String>,
    pub uploads: Vec<String>,
}

fn available(limit: Option<usize>, reserved: usize, count: usize) -> usize {
    limit
        .map(|n| n.saturating_sub(reserved))
        .unwrap_or(count)
        .min(count)
}

fn upload_score(v: &ManagedView) -> f64 {
    // 槽位按种子消耗，使用绝对上传与需求，不按 GiB 削弱大种。
    let actual = v.upload_speed as f64 / (v.upload_speed as f64 + 256.0 * 1024.0);
    0.7 * actual + 0.3 * (scoring::predicted_upload_value(v) / 2.0)
}

/// 下载方向兼顾完成已有工作与目标收益；上传方向按目标配额分池，魔力池贪心重算完整 B/h。
/// 既有活动种得到 20% 死区，稳定同分用 hash 决定，避免每轮踢掉刚建立的连接。
pub fn plan(
    candidates: &[QueueCandidate<'_>],
    limits: QueueLimits,
    reserved: ReservedSlots,
    upload_share: u8,
    read_only_portfolio: &[ManagedView],
    magic: &MagicModel,
    probe_epoch: usize,
) -> QueuePlan {
    let mut downloads: Vec<usize> = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| c.downloading)
        .map(|(i, _)| i)
        .collect();
    let mut seeds: Vec<usize> = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| !c.downloading)
        .map(|(i, _)| i)
        .collect();
    let total = available(limits.active, reserved.active, candidates.len());
    let download_cap = available(limits.downloads, reserved.downloads, downloads.len()).min(total);
    let mut nd = download_cap;
    let nu = available(limits.uploads, reserved.uploads, seeds.len());
    // 总槽比方向槽之和更紧时，下载最多占一半；同时保留一个取得新收益的下载位。
    // 没有上传位/种子时允许下载用满。单槽先完成下载，完成后自动转做种。
    if total > 1 && nu > 0 && nd + nu > total {
        nd = nd.min((total / 2).max(1));
    }
    let nu = nu.min(total.saturating_sub(nd));
    nd = nd.max(total.saturating_sub(nu).min(download_cap));
    let max_bonus = downloads
        .iter()
        .map(|&i| candidates[i].completion_bonus)
        .fold(0.0_f64, f64::max)
        .max(1.0);
    let share = upload_share.min(100) as f64 / 100.0;
    let download_score = |i: usize| {
        let c = &candidates[i];
        let v = c.view;
        let objective = share * upload_score(v) + (1.0 - share) * c.completion_bonus / max_bonus;
        let progress = v.progress.clamp(0.0, 1.0);
        let finishing = 0.4 * progress + if c.download_speed > 0 { 0.4 } else { 0.0 };
        let urgent = if v.is_free && v.free_remaining_secs > 0 && v.free_remaining_secs <= 3600 {
            0.3 * progress
        } else {
            0.0
        };
        (objective + finishing + urgent) * if c.active { 1.2 } else { 1.0 }
    };
    downloads.sort_by(|&a, &b| {
        candidates[b]
            .has_source
            .cmp(&candidates[a].has_source)
            .then_with(|| download_score(b).total_cmp(&download_score(a)))
            .then_with(|| {
                candidates[a]
                    .view
                    .info_hash
                    .cmp(&candidates[b].view.info_hash)
            })
    });
    let mut result = QueuePlan {
        downloads: downloads
            .iter()
            .take(nd)
            .map(|&i| candidates[i].view.info_hash.clone())
            .collect(),
        uploads: vec![],
    };
    // 无吞吐的下载不能永久占住仅有的下载位；按同一探测周期试一个其他有源任务。
    if nd > 0 && downloads.len() > nd {
        let last = downloads[nd - 1];
        if candidates[last].download_speed == 0 {
            let mut pool: Vec<_> = downloads
                .iter()
                .copied()
                .filter(|&i| candidates[i].has_source)
                .collect();
            pool.sort_by(|&a, &b| {
                candidates[a]
                    .view
                    .info_hash
                    .cmp(&candidates[b].view.info_hash)
            });
            if !pool.is_empty() {
                let probe = pool[probe_epoch % pool.len()];
                let hash = &candidates[probe].view.info_hash;
                if !result.downloads.contains(hash) {
                    result.downloads[nd - 1] = hash.clone();
                }
            }
        }
    }
    if nu == seeds.len() {
        result.uploads = seeds
            .iter()
            .map(|&i| candidates[i].view.info_hash.clone())
            .collect();
        return result;
    }
    let mut portfolio = read_only_portfolio.to_vec();
    let mut chosen = vec![];
    // H&R 尚未完成的种优先获得做种槽位，不能让目标偏好饿死义务。
    seeds.sort_by(|&a, &b| {
        candidates[a]
            .view
            .hnr_satisfied
            .cmp(&candidates[b].view.hnr_satisfied)
            .then_with(|| {
                upload_score(candidates[b].view).total_cmp(&upload_score(candidates[a].view))
            })
            .then_with(|| {
                candidates[a]
                    .view
                    .info_hash
                    .cmp(&candidates[b].view.info_hash)
            })
    });
    for &i in seeds
        .iter()
        .filter(|&&i| !candidates[i].view.hnr_satisfied)
        .take(nu)
    {
        chosen.push(i);
        portfolio.push(candidates[i].view.clone());
    }
    seeds.retain(|i| !chosen.contains(i));
    let target_upload = ((nu as f64 * share).round() as usize).min(nu);
    let mut probe_pool: Vec<usize> = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            !c.downloading
                && c.view.hnr_satisfied
                && c.view.upload_speed <= scoring::FORCE_SEED_IDLE_BPS
        })
        .map(|(i, _)| i)
        .collect();
    probe_pool.sort_by(|&a, &b| {
        candidates[a]
            .view
            .info_hash
            .cmp(&candidates[b].view.info_hash)
    });
    while chosen.len() < nu && !seeds.is_empty() {
        let use_upload = chosen.len() < target_upload;
        let before = scoring::magic_breakdown(&portfolio, magic).hourly;
        let score = |i: usize| {
            let c = &candidates[i];
            let value = if use_upload {
                upload_score(c.view)
            } else {
                let mut with = portfolio.clone();
                with.push(c.view.clone());
                (scoring::magic_breakdown(&with, magic).hourly - before).max(0.0)
            };
            value * if c.active { 1.2 } else { 1.0 }
        };
        let mut best = seeds
            .iter()
            .copied()
            .max_by(|&a, &b| {
                score(a).total_cmp(&score(b)).then_with(|| {
                    candidates[b]
                        .view
                        .info_hash
                        .cmp(&candidates[a].view.info_hash)
                })
            })
            .unwrap();
        // 上传池尚有闲置位时，最多用一个位探测冷却种，避免暂停种因旧人数永远饿死。
        // 有实际上传的候选保留；探测名额每 15 分钟稳定轮转，由现有 monitor cron 消费。
        if use_upload
            && target_upload >= 2
            && chosen.len() + 1 == target_upload
            && candidates[best].view.upload_speed <= scoring::FORCE_SEED_IDLE_BPS
            && !probe_pool.is_empty()
        {
            let probe = probe_pool[probe_epoch % probe_pool.len()];
            if seeds.contains(&probe) {
                best = probe;
            }
        }
        chosen.push(best);
        portfolio.push(candidates[best].view.clone());
        seeds.retain(|&i| i != best);
    }
    result.uploads = chosen
        .iter()
        .map(|&i| candidates[i].view.info_hash.clone())
        .collect();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(hash: &str, size: f64, up: u64) -> ManagedView {
        serde_json::from_value(serde_json::json!({
            "site_id":"test", "torrent_id":hash, "info_hash":hash, "name":hash,
            "size_bytes":(size * 1073741824.0) as u64, "size_gb":size, "save_path":"/d", "state":"uploading",
            "uploaded_bytes":0, "ratio":1.0, "upload_speed":up, "seeding_secs":100000,
            "idle_secs":0, "min_seed_secs":0, "target_ratio":0.0, "hnr_satisfied":true, "protected":false,
            "discount":"free", "is_free":true, "free_remaining_secs":86400,
            "seeders":2, "leechers":10, "upload_per_gb":0.0, "site_extra":{}
        })).unwrap()
    }
    fn candidate(v: &ManagedView, downloading: bool, active: bool) -> QueueCandidate<'_> {
        QueueCandidate {
            view: v,
            downloading,
            active,
            download_speed: 0,
            completion_bonus: scoring::estimate_bonus_rate(v, &MagicModel::default()),
            has_source: true,
        }
    }
    fn run(
        c: &[QueueCandidate<'_>],
        limits: QueueLimits,
        reserved: ReservedSlots,
        share: u8,
    ) -> QueuePlan {
        plan(c, limits, reserved, share, &[], &MagicModel::default(), 0)
    }
    #[test]
    fn respects_each_cap_zero_and_external_reservations() {
        let vs: Vec<_> = (0..8).map(|i| view(&i.to_string(), 10.0, 100)).collect();
        let cs: Vec<_> = vs
            .iter()
            .enumerate()
            .map(|(i, v)| candidate(v, i < 4, false))
            .collect();
        for d in 0..=5 {
            for u in 0..=5 {
                for total in 0..=6 {
                    for reserved in 0..=2 {
                        let p = run(
                            &cs,
                            QueueLimits {
                                downloads: Some(d),
                                uploads: Some(u),
                                active: Some(total),
                            },
                            ReservedSlots {
                                downloads: reserved,
                                uploads: reserved,
                                active: reserved * 2,
                            },
                            50,
                        );
                        assert!(p.downloads.len() <= d.saturating_sub(reserved));
                        assert!(p.uploads.len() <= u.saturating_sub(reserved));
                        assert!(
                            p.downloads.len() + p.uploads.len()
                                <= total.saturating_sub(reserved * 2)
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn upload_goal_keeps_actual_producer_over_large_cold_seed() {
        let mut hot = view("hot", 1.0, 1024 * 1024);
        hot.leechers = 20;
        let mut cold = view("cold", 200.0, 0);
        cold.leechers = 0;
        let cs = [candidate(&hot, false, true), candidate(&cold, false, false)];
        let limits = QueueLimits {
            uploads: Some(1),
            ..Default::default()
        };
        assert_eq!(
            run(&cs, limits, ReservedSlots::default(), 100).uploads,
            vec!["hot"]
        );
        assert_eq!(
            run(&cs, limits, ReservedSlots::default(), 0).uploads,
            vec!["cold"]
        );
    }
    #[test]
    fn hnr_obligation_is_first_and_incumbent_has_dead_zone() {
        let incumbent = view("incumbent", 10.0, 0);
        let slightly_better = view("challenger", 11.0, 0);
        let cs = [
            candidate(&incumbent, false, true),
            candidate(&slightly_better, false, false),
        ];
        let limits = QueueLimits {
            uploads: Some(1),
            ..Default::default()
        };
        assert_eq!(
            run(&cs, limits, ReservedSlots::default(), 0).uploads,
            vec!["incumbent"]
        );
        let mut duty = view("duty", 1.0, 0);
        duty.hnr_satisfied = false;
        let cs = [
            candidate(&incumbent, false, true),
            candidate(&duty, false, false),
        ];
        assert_eq!(
            run(&cs, limits, ReservedSlots::default(), 0).uploads,
            vec!["duty"]
        );
    }
    #[test]
    fn finishes_download_and_does_not_waste_idle_total_slots() {
        let mut almost = view("almost", 1.0, 0);
        almost.progress = 0.95;
        let fresh = view("fresh", 10.0, 0);
        let seed = view("seed", 10.0, 0);
        let mut ongoing = candidate(&almost, true, true);
        ongoing.download_speed = 1024 * 1024;
        let cs = [
            ongoing,
            candidate(&fresh, true, false),
            candidate(&seed, false, true),
        ];
        let limits = QueueLimits {
            downloads: Some(1),
            uploads: Some(1),
            active: Some(2),
        };
        assert_eq!(
            run(&cs, limits, ReservedSlots::default(), 100).downloads,
            vec!["almost"]
        );
        let limits = QueueLimits {
            downloads: Some(4),
            uploads: Some(4),
            active: Some(3),
        };
        let p = run(&cs, limits, ReservedSlots::default(), 100);
        assert_eq!(p.downloads.len() + p.uploads.len(), 3);
    }
    #[test]
    fn probe_changes_only_an_idle_upload_slot() {
        let mut hot = view("hot", 1.0, 1024 * 1024);
        hot.leechers = 20;
        let a = view("a", 1.0, 0);
        let b = view("b", 1.0, 0);
        let c = view("c", 1.0, 0);
        let cs = [
            candidate(&hot, false, true),
            candidate(&a, false, false),
            candidate(&b, false, false),
            candidate(&c, false, false),
        ];
        let limits = QueueLimits {
            uploads: Some(2),
            ..Default::default()
        };
        let first = plan(
            &cs,
            limits,
            ReservedSlots::default(),
            100,
            &[],
            &MagicModel::default(),
            0,
        );
        let next = plan(
            &cs,
            limits,
            ReservedSlots::default(),
            100,
            &[],
            &MagicModel::default(),
            1,
        );
        assert!(first.uploads.contains(&"hot".to_string()));
        assert!(next.uploads.contains(&"hot".to_string()));
        assert_ne!(first, next);
    }
}
