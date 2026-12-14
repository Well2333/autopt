//! PT 收益经济学价值评分与回收候选选择（spec §18/§19）。纯逻辑。

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use crate::magic::MagicModel;
use crate::model::ManagedView;

/// 价值分各分量权重。
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ScoringWeights {
    pub w_up: f64,
    pub w_bonus: f64,
    pub w_free: f64,
    pub w_sat: f64,
    pub w_idle: f64,
}

/// 优化目标预设。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Objective {
    #[default]
    Balanced,
    MaxUpload,
    MaxBonus,
}

impl Objective {
    /// 出厂默认权重。
    pub fn weights(&self) -> ScoringWeights {
        match self {
            // 均衡：上传与魔力对等，免费有实质权重；惩罚适中（各分量已归一到可比尺度）。
            Objective::Balanced => ScoringWeights {
                w_up: 1.0,
                w_bonus: 1.0,
                w_free: 0.8,
                w_sat: 0.5,
                w_idle: 0.5,
            },
            Objective::MaxUpload => ScoringWeights {
                w_up: 2.2,
                w_bonus: 0.3,
                w_free: 1.2,
                w_sat: 0.9,
                w_idle: 0.9,
            },
            Objective::MaxBonus => ScoringWeights {
                w_up: 0.3,
                w_bonus: 2.2,
                w_free: 0.4,
                w_sat: 0.1,
                w_idle: 0.3,
            },
        }
    }
}

/// 在两组权重间线性插值（`t∈[0,1]`，0=a、1=b）。用于「浮动自适应」按成熟度 κ 混合
/// MaxUpload↔MaxBonus 两个预设，实现权重随需求平滑漂移。
pub fn lerp_weights(a: &ScoringWeights, b: &ScoringWeights, t: f64) -> ScoringWeights {
    let t = t.clamp(0.0, 1.0);
    let l = |x: f64, y: f64| x + (y - x) * t;
    ScoringWeights {
        w_up: l(a.w_up, b.w_up),
        w_bonus: l(a.w_bonus, b.w_bonus),
        w_free: l(a.w_free, b.w_free),
        w_sat: l(a.w_sat, b.w_sat),
        w_idle: l(a.w_idle, b.w_idle),
    }
}

/// 饱和映射 x/(x+k) → [0,1)，k 为半饱和点。用于把无界量归一到可比尺度。
#[inline]
fn sat(x: f64, k: f64) -> f64 {
    let x = x.max(0.0);
    x / (x + k)
}

/// candidate_score 中单种内层魔力键的归一参考。组合增删决策不得使用该近似，
/// 必须调用 magic_breakdown 重算完整 M-Team 公式。
const BONUS_NORM: f64 = 50.0;
/// 删官方保普通的"苛刻"裕度:普通候选的(稳态)每GB魔力须 ≥ 官方每GB魔力的此倍数才允许牺牲官方。
/// >1 体现"官方溢价永久、普通稀缺红利会随做种人数增长而蒸发"——默认 1.5 偏保护官方。
pub const OFFICIAL_SACRIFICE_MARGIN: f64 = 1.5;
/// 普通种稀缺红利的"持久比例"(稳态衰减):0=红利全部蒸发(稳态 rarity→1)、1=完全持久。
/// 默认 0.5(保守:假设一半稀缺红利会随做种人数增长而消失)。配合上面裕度,使删官方极苛刻。
pub const STEADY_REGULAR_DECAY: f64 = 0.5;

// ===================== 账号级基础 A 前 50 感知(软坍缩回收) =====================
// 背景：m-team 的基础 A 对全部完整做种（含官方）按贡献只取前 50。落在第 51+ 名的非官方没有 P，
// 因而魔力为 0；官方即使不在 A 前 50 仍有额外 P。若槽外非官方又不上传，就是纯占空间的“僵尸”。
// 以下把 A 的前 50 名次注入回收价值。

/// 槽外非官方魔力坍缩下限:超出 50 魔力槽的非官方种,其"魔力价值"坍缩到此值(0=完全无魔力贡献)。
pub const OUT_OF_SLOT_BONUS_FLOOR: f64 = 0.0;
/// 槽感知软坍缩过渡比:`base 贡献 / 槽 cutoff` ≥1 保满魔力、≤此值坍缩到 floor、之间线性。
/// 软过渡(非硬名次切)避免第 49/50 名种每轮因 seeders 微抖价值跳变导致 delete/re-add 抖动。
pub const SLOT_COLLAPSE_RATIO: f64 = 0.7;
/// 清"僵尸非官方"时的上传价值保留线:`upload_value` ≥ 此值的在传非官方一律保住(保上行),不清。
pub const ZOMBIE_UPLOAD_KEEP: f64 = 0.10;
/// 累计上传信用的闲置半衰期：有可信 idle 时，历史成绩逐步让位给近期产出。
pub const UPLOAD_HISTORY_HALF_LIFE_SECS: i64 = 259_200; // 3 天
/// 累计上传信用衰减下限；保留少量信誉，但不允许高历史 ratio 永久免于清理。
pub const UPLOAD_HISTORY_FLOOR: f64 = 0.05;
/// 新囤**官方**大种的 churn 免死窗(秒):plan_placement 中做种 < 此值的官方 victim 不被更新官方候选换出。
/// 官方囤起来是供后续长期刷魔力、需时间累积,故给足 3 天保护窗,防限免刚囤就被更新官方短路换掉。
pub const HOARD_PROTECT_RECENT_SECS: i64 = 259_200; // 3 天
/// 清**非官方僵尸**的 recency 宽限(秒):做种 < 此值的非官方免于清理,只给"新种证明能上传"的短暂窗口。
/// 远短于官方囤种保护——非官方槽外零魔力种若几小时还跑不出上传即该轮替(用户策略:跑不出速度就换掉)。
pub const ZOMBIE_PROTECT_RECENT_SECS: i64 = 21_600; // 6 小时
/// 「冷种换热种」的 recency 宽限(秒):做种 < 此值的种免于冷种轮替。比僵尸清理(6h)更长——冷种轮替会删
/// **仍在魔力槽内**的种,更激进,故给足 1 天让新种有充分时间吸引 leecher、证明上传价值,再谈换掉。
pub const COLD_ROTATE_PROTECT_RECENT_SECS: i64 = 86_400; // 24 小时
/// 连接集中度半饱和体积(GB):`sat(size, 此值)`,用于回收次级 tie-break"每GB价值近似相等时优先保大种"。
pub const CONC_HALF_GB: f64 = 40.0;
/// 集中度在 plan_placement victim 排序里的权重:远小于典型 value_per_gb,仅在近似相等时决定去留、绝不翻转真实价值差。
pub const CONC_RECLAIM_WEIGHT: f64 = 0.05;

/// 单个种子的「魔力贡献」内层键(校准自站点标定,原语由 `MagicModel` 注入):
/// `体积贡献 × 稀缺度 rarity × 时间因子(种龄)`；m-team 普通种体积贡献为 S，官方种为 S^1.5。
/// 注:该内层键只可作同一持仓下的启发式排序；组合增删必须调用 `magic_breakdown` 重算外层公式。
pub fn estimate_bonus_rate(mv: &ManagedView, m: &MagicModel) -> f64 {
    if !mv.magic_eligible {
        return 0.0; // 永久不完整种(partial)恒产 0 魔力。
    }
    m.size_contribution(mv.size_gb, mv.official) * m.rarity(mv.seeders) * m.time_factor(mv.age_secs)
}

/// 免费分 [0,1]：免费基础分 0.6，free 窗口越长加成越高（有更多时间产生上传）。
fn free_credit(mv: &ManagedView) -> f64 {
    if !mv.is_free {
        return 0.0;
    }
    0.6 + 0.4 * sat(mv.free_remaining_secs as f64, 24.0 * 3600.0)
}

/// 上传速率归一（MB/s，log 压缩避免极端值主导）。
fn upload_rate_norm(mv: &ManagedView) -> f64 {
    let mbps = mv.upload_speed as f64 / 1_048_576.0;
    (1.0 + mbps).ln()
}

/// 饱和惩罚 [0,1]：有人做种却没人下载，边际上传贡献低；做种越多惩罚越大。
fn saturation_penalty(mv: &ManagedView) -> f64 {
    if mv.leechers == 0 {
        sat(mv.seeders as f64, 50.0)
    } else {
        0.0
    }
}

/// 闲置惩罚 [0,1]：长期零上传，闲置越久惩罚越大。
fn idle_penalty(mv: &ManagedView) -> f64 {
    if mv.upload_speed == 0 {
        sat(mv.idle_secs as f64 / 3600.0, 12.0)
    } else {
        0.0
    }
}

/// 综合价值分（越高越值得保留）。用于在管种子的回收排序。
pub fn value(mv: &ManagedView, w: &ScoringWeights, m: &MagicModel) -> f64 {
    w.w_up * upload_rate_norm(mv) + w.w_bonus * estimate_bonus_rate(mv, m) + w.w_free * free_credit(mv)
        - w.w_sat * saturation_penalty(mv)
        - w.w_idle * idle_penalty(mv)
}

/// 单位空间收益（用于回收排序）。
pub fn value_per_gb(mv: &ManagedView, w: &ScoringWeights, m: &MagicModel) -> f64 {
    value(mv, w, m) / mv.size_gb.max(1e-6)
}

/// 候选种子的「优秀度」评分（用于扫描时挑选最值得下的种子）。
///
/// 魔力分量采用校准后的单种内层贡献（普通 S、官方 S^1.5 × 稀缺 × 时间），归一后与「上传量预期
/// （leechers·折扣）」「免费加成」按账号 `objective` 权重综合。越高越值得下载。
/// 魔力候选真实排序与替换由 `magic_breakdown` 重算完整组合；本函数只用于上传候选混合评分。
/// 上传竞争因子 (0,1]：做种人数（竞争对手）越多，你能分到的下载需求越少。
/// `1/(1+seeders/10)`：独种=1.0、10 人≈0.5、越多越趋 0。是「刷上行」的核心变量之一
/// （上传量主要取决于下载人数 leechers 与做种人数 seeders 的此消彼长）。
/// 注：当前为简单固定权重；上行本就粗粒度且因环境而异，按下载器本地自适应即可（云端调参已弃）。
fn swarm_competition(seeders: u64) -> f64 {
    1.0 / (1.0 + seeders as f64 / 10.0)
}

/// 源可用性因子 [0,1)：`sat(seeders, 2)`——0 源=0、1 源≈0.33、3 源=0.6、5 源≈0.71、20 源≈0.91。
///
/// 实证依据（2026-07-06 本机队 3.5 天观测）：**0 完整源阶段上传≈0**（手里没有块可转传，
/// leechers 再多也传不出）；上行甜点区是「已出现源(≥1，最好 3~20)且 leechers 高」——该组
/// 24h 上行是 s≤2 组的 ~6 倍。与 `swarm_competition` 相乘后峰值自然落在 s≈3~8（供给已存在、
/// 竞争仍少），s=0 归零（终结「评分把 0 源当满分」的病根），s=1~2 保留折扣后的中等分
/// （低-非零 seeders 仍是优质形态，不过狠）。
fn source_availability(seeders: u64) -> f64 {
    sat(seeders as f64, 2.0)
}

/// 「预测口径」上传价值 [0,2)：需求(leechers) × 源可用性(seeders) ÷ 竞争(seeders) × 折扣倍数。
/// 候选与在管种**同口径**（都只用 seeders/leechers/discount，不用实测 upspeed），
/// 供「组合反馈式准入」公平比较（冷启动也可用，因不依赖实测产出）。
pub fn predicted_upload_value(mv: &ManagedView) -> f64 {
    sat(mv.leechers as f64, 8.0)
        * source_availability(mv.seeders)
        * swarm_competition(mv.seeders)
        * mv.discount.upload_multiplier()
}

/// 单种「基础魔力贡献」内层项 `a = time · S · rarity(seeders)`。
/// 官方种也参与基础 A 的前 50；官方额外 P 池另算且不受 50 上限。
pub fn base_bonus_contribution(mv: &ManagedView, m: &MagicModel) -> f64 {
    if !mv.magic_eligible {
        return 0.0; // 永久不完整种(partial)不占魔力槽、回收按零魔力排。
    }
    mv.size_gb * m.rarity(mv.seeders) * m.time_factor(mv.age_secs)
}

/// 单个官方种对 P 根号内部求和项的贡献；非官方或不完整种为 0。
pub fn official_bonus_contribution(mv: &ManagedView, m: &MagicModel) -> f64 {
    if !mv.magic_eligible || !mv.official {
        return 0.0;
    }
    m.size_contribution(mv.size_gb, true)
        * m.rarity(mv.seeders)
        * m.time_factor(mv.age_secs)
}

/// M-Team 完整每小时魔力公式的分解结果。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MagicBreakdown {
    /// 基础做种值 A：所有完整做种（含官方）按单项降序只取前 N。
    pub base_sum: f64,
    /// 官方池 P 根号内的求和项。
    pub official_inner_sum: f64,
    /// 官方加成百分比 P。
    pub official_percent: f64,
    /// B0·2/π·atan(A/L)。
    pub base_hourly: f64,
    /// B = base_hourly·(1+P/100)。
    pub hourly: f64,
}

/// 按 M-Team 官方公式计算一个完整持仓组合的每小时魔力。
///
/// 这是组合增删的唯一正确比较口径：每次候选加入、victim 删除后都应重算，而不能把单种
/// S^1.5 内层项除以体积当成最终单位空间收益。
pub fn magic_breakdown(views: &[ManagedView], m: &MagicModel) -> MagicBreakdown {
    // 同一账号在多个下载器重复挂同一种只计一次魔力。
    let mut seen = HashSet::new();
    let unique: Vec<&ManagedView> = views
        .iter()
        .filter(|v| {
            let key = if !v.torrent_id.is_empty() {
                format!("tid:{}:{}", v.site_id, v.torrent_id)
            } else if !v.info_hash.is_empty() {
                format!("hash:{}", v.info_hash.to_ascii_lowercase())
            } else {
                format!("fallback:{}:{}", v.name, v.size_bytes)
            };
            seen.insert(key)
        })
        .collect();
    let mut base_terms: Vec<f64> = unique
        .iter()
        .copied()
        .filter(|v| v.magic_eligible)
        .map(|v| base_bonus_contribution(v, m))
        .filter(|v| v.is_finite() && *v > 0.0)
        .collect();
    base_terms.sort_by(|a, b| b.total_cmp(a));
    let base_sum: f64 = base_terms.into_iter().take(m.regular_slot_cap).sum();
    let official_inner_sum: f64 = unique
        .iter()
        .copied()
        .map(|v| official_bonus_contribution(v, m))
        .filter(|v| v.is_finite() && *v > 0.0)
        .sum();
    let official_percent = official_inner_sum.sqrt();
    let base_hourly = if m.base_saturation_scale > 0.0 {
        m.base_hourly_cap
            * (2.0 / std::f64::consts::PI)
            * (base_sum / m.base_saturation_scale).atan()
    } else {
        0.0
    };
    MagicBreakdown {
        base_sum,
        official_inner_sum,
        official_percent,
        base_hourly,
        hourly: base_hourly * (1.0 + official_percent / 100.0),
    }
}

pub fn candidate_score(mv: &ManagedView, w: &ScoringWeights, m: &MagicModel) -> f64 {
    // 上传预期 [0,2)：需求(leechers)/竞争(seeders)×折扣（与准入同口径）。
    let upload_expect = predicted_upload_value(mv);
    // 魔力贡献(校准):普通 S、官方 S^1.5 × 稀缺 × 时间。归一到与上传/免费可比尺度。
    // 注：基础 A 对全部完整做种（含官方）只取前 50；魔力候选最终由完整组合公式裁决。
    // 这里不再用旧的全局 SATURATED_BASE_FACTOR 拍平折扣（那是伪 50 建模）。
    let bonus = estimate_bonus_rate(mv, m) / BONUS_NORM;
    let free = free_credit(mv);
    // 复用 w_sat 抑制「无人下载」的种子（上传预期为 0 时）
    let sat_pen = if mv.leechers == 0 { sat(mv.seeders as f64, 50.0) } else { 0.0 };
    w.w_up * upload_expect + w.w_bonus * bonus + w.w_free * free - w.w_sat * sat_pen
}

/// 删官方保普通的"苛刻"判定（纯逻辑，长期魔力最优）。返回 true=允许牺牲该官方种 `o`。
///
/// **设计理念（重要，避免误读为"死逻辑"）**：为普通种牺牲官方种，本就是**极低概率的边角事件**——
/// 它只在「**刚初始化一个下载器 / 可用资源极少（同站非官方做种远不满 50 个槽）**」这种冷启动/稀缺场景下，
/// 为了**当下就能拿到更大的魔力**而做的取舍。**正常稳态下就不该触发**：一旦非官方做种攒到 50 槽，硬条件即
/// 永久关闭此路；即便未满槽，软条件的裕度也要求普通种**显著且可持续地**胜过官方，才允许牺牲。因此在默认
/// 保守常量下它**几乎/从不**真的触发，这是**有意为之**（官方种独立加成、体积超线性、永不受 50 槽限，长期价值
/// 远高，绝不轻易牺牲），并非 bug。官方种仍可经 `select_reclaim` 的末位链在真正无它可删时被删，故非"永不可删"。
/// 若未来希望冷启动阶段更积极地为高稀缺普通种让位，可调低 `OFFICIAL_SACRIFICE_MARGIN`（属策略标定、需实测）。
///
/// 经济学(两路 subagent 推导收敛):
/// - **硬条件**:普通在管数 < 50（`slot_cap`）。满槽时边际普通种魔力≈0，删官方保普通永不最优。
/// - **软条件**:普通候选的(稳态)每GB魔力 > 官方每GB魔力 × 裕度。m-team 官方每GB =
///   sqrt(S_O)·rarity_O·time_O；普通每GB稀缺红利会随做种人数增长蒸发，
///   故用裕度(>1)要求普通显著且可持续地胜出。
pub fn should_sacrifice_official(
    o: &ManagedView,
    challenger_regular_vpg: f64,
    regular_count: usize,
    slot_cap: usize,
    m: &MagicModel,
) -> bool {
    if regular_count >= slot_cap {
        return false; // 硬条件:普通槽已满 → 绝不删官方保普通
    }
    let o_vpg = estimate_bonus_rate(o, m) / o.size_gb.max(1e-6);
    challenger_regular_vpg > o_vpg * OFFICIAL_SACRIFICE_MARGIN
}

/// 普通候选的"稳态每GB魔力"(保守):稀缺红利按其会随做种增长而衰减打折，体现"红利是暂时的"。
/// 用 rarity 的红利部分 (rarity−1) 打 `decay` 折扣后 +1。decay=0→视为完全蒸发(=1)；1→不衰减。
pub fn steady_regular_vpg(seeders: u64, decay: f64, m: &MagicModel) -> f64 {
    let bonus = (m.rarity(seeders) - 1.0) * decay.clamp(0.0, 1.0);
    1.0 + bonus
}

/// 含"官方有条件保护"的回收资格:protected/HnR 仍优先排除；官方种须通过 `should_sacrifice_official`
/// 才可作为 victim；普通种照常。`challenger_regular_vpg`=促使回收的普通候选稳态每GB魔力。
pub fn reclaim_eligible_guarded(
    mv: &ManagedView,
    allow_break_hnr: bool,
    challenger_regular_vpg: f64,
    regular_count: usize,
    slot_cap: usize,
    m: &MagicModel,
) -> bool {
    if !reclaim_eligible(mv, allow_break_hnr) {
        return false;
    }
    if mv.official {
        return should_sacrifice_official(mv, challenger_regular_vpg, regular_count, slot_cap, m);
    }
    true
}

/// 「上传潜力」[0,2)：衡量一个种子能带来多少上传量，用于判断是否值得动用「额外缓存容量」。
///
/// = 需求 × 折扣倍数 × 体积：
/// - 需求 `sat(leechers,8)` [0,1)：有人下载才能上传，下载者越多潜力越大；leechers=0 → 0。
/// - 折扣倍数 {1,2}：2xfree 上传翻倍计入，ROI 最高。
/// - 体积 `sat(size_gb,30)` [0,1)：单个下载者能从你这取走的数据越多，总上传潜力越大。
///
/// 三者相乘，使「冷门 / 小种 / 无人下载」自然落到很低分——只有又热、又大、（最好 2xfree）的
/// 种子才拿得到高分，配得上稀缺的突发缓存空间。
pub fn upload_potential(mv: &ManagedView) -> f64 {
    let demand = sat(mv.leechers as f64, 8.0);
    let volume = sat(mv.size_gb, 30.0);
    // 源可用性：0 源的种传不出任何数据（实证），再热再大也没有上传潜力，不配破例/突发空间。
    demand * source_availability(mv.seeders) * mv.discount.upload_multiplier() * volume
}

/// 动用「额外缓存容量」收种的上传潜力门槛：低于此值不配占用突发空间。
/// 0.4 ≈「很热的大体积普通 free（如 ~50GB、100+ 下载者、源充足）」或「中等热度的 2xfree 大种」
/// （原 0.5 按无源可用性因子标定；引入 `source_availability`(s≥8→~0.8) 后同标的等效值 ≈0.4）。
pub const HIGH_UPLOAD_POTENTIAL: f64 = 0.4;

// ===================== 回收：双维度实时价值 + 双排行取低移除 =====================

/// 上行价值 [0,1)（回收用，实时）：当前上行速率为主 + 单位空间累计上传。
/// 有可信闲置时长时，累计上传信用按 3 天半衰并收敛到 5% 下限；`idle_secs<=0` 视为未知，保持旧行为。
fn upload_history_decay(idle_secs: i64) -> f64 {
    if idle_secs <= 0 {
        return 1.0;
    }
    let half_lives = idle_secs as f64 / UPLOAD_HISTORY_HALF_LIFE_SECS as f64;
    UPLOAD_HISTORY_FLOOR + (1.0 - UPLOAD_HISTORY_FLOOR) * 2f64.powf(-half_lives)
}

pub fn upload_value(mv: &ManagedView) -> f64 {
    let rate = sat(mv.upload_speed as f64 / 1_048_576.0, 1.0); // 当前上行 MB/s 归一
    let per_gb = sat(mv.upload_per_gb, 1.0) * upload_history_decay(mv.idle_secs);
    0.6 * rate + 0.4 * per_gb
}

/// 魔力价值 [0,1)（回收用，实时）：每 GB 魔力性价比 = 估算魔力 / 体积，归一。
/// 大/冷/官方/久 → 高。
pub fn bonus_value(mv: &ManagedView, m: &MagicModel) -> f64 {
    let per_gb = estimate_bonus_rate(mv, m) / mv.size_gb.max(1e-6);
    sat(per_gb, 2.0)
}

/// 账号级基础 A 前 N 的入选门槛值：对全部完整在管种（含官方）按基础魔力贡献
/// `base_bonus_contribution = time·S·rarity` 降序,可见槽 `visible = slot_cap − nonmanaged_seeds`,
/// 返回第 `visible` 名(1-based)之值 = "留在槽内的最低魔力贡献"。
/// - 槽未满(完整种数 < visible)→ `0.0`(cutoff=0 表示“不坍缩任何种”,全部视为在槽内);
/// - 非托管已占满目标名次(visible==0)→ `+∞`(所有托管非官方都在槽外,全坍缩);
/// - 否则 → 第 `visible` 名之值。与准入侧 `admit_bonus` 的 `base_pool_desc[visible-1]` **同源**,
///   闭合"准入↔回收"环:能被准入进槽的回收侧就认它有魔力;挤不进的回收侧视其魔力为 0。
pub fn regular_slot_cutoff(
    views: &[ManagedView],
    slot_cap: usize,
    nonmanaged_seeds: usize,
    m: &MagicModel,
) -> f64 {
    let visible = slot_cap.saturating_sub(nonmanaged_seeds);
    if visible == 0 {
        return f64::INFINITY;
    }
    let mut terms: Vec<f64> = views
        .iter()
        .filter(|v| v.magic_eligible)
        .map(|v| base_bonus_contribution(v, m))
        .collect();
    if terms.len() < visible {
        return 0.0;
    }
    terms.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    terms[visible - 1]
}

/// 账号级基础 A 前 N 的确定性成员表。完整官方种同样参与基础 A；同贡献按稳定键打破平局。
pub fn regular_slot_members(
    views: &[ManagedView],
    slot_cap: usize,
    nonmanaged_seeds: usize,
    m: &MagicModel,
) -> Vec<bool> {
    let mut members = vec![false; views.len()];
    let visible = slot_cap.saturating_sub(nonmanaged_seeds);
    if visible == 0 {
        return members;
    }
    let mut idx: Vec<usize> = views
        .iter()
        .enumerate()
        .filter(|(_, v)| v.magic_eligible)
        .map(|(i, _)| i)
        .collect();
    idx.sort_by(|&a, &b| {
        base_bonus_contribution(&views[b], m)
            .partial_cmp(&base_bonus_contribution(&views[a], m))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| views[a].info_hash.cmp(&views[b].info_hash))
            .then_with(|| views[a].torrent_id.cmp(&views[b].torrent_id))
            .then_with(|| views[a].name.cmp(&views[b].name))
            .then_with(|| a.cmp(&b))
    });
    for i in idx.into_iter().take(visible) {
        members[i] = true;
    }
    members
}

/// 槽感知魔力乘子 [floor,1](纯逻辑):
/// - 官方种恒 `1.0`(独立无上限池,永不坍缩);`cutoff<=0`(槽未满/无坍缩)恒 `1.0`;
/// - `cutoff=+∞`(非托管占满槽)→ `floor`(所有非官方全坍缩);
/// - 否则按 `ratio = base_bonus_contribution / cutoff` 软过渡:ratio≥1(在槽内)→1、
///   ratio≤SLOT_COLLAPSE_RATIO(明显槽外)→floor、之间线性(抗边界抖动)。
pub fn slot_bonus_multiplier(mv: &ManagedView, cutoff: f64, m: &MagicModel) -> f64 {
    if !mv.magic_eligible {
        return OUT_OF_SLOT_BONUS_FLOOR;
    }
    if mv.official || cutoff <= 0.0 {
        return 1.0;
    }
    if cutoff.is_infinite() {
        return OUT_OF_SLOT_BONUS_FLOOR;
    }
    let ratio = base_bonus_contribution(mv, m) / cutoff;
    if ratio >= 1.0 {
        1.0
    } else if ratio <= SLOT_COLLAPSE_RATIO {
        OUT_OF_SLOT_BONUS_FLOOR
    } else {
        let t = (ratio - SLOT_COLLAPSE_RATIO) / (1.0 - SLOT_COLLAPSE_RATIO);
        OUT_OF_SLOT_BONUS_FLOOR + t * (1.0 - OUT_OF_SLOT_BONUS_FLOOR)
    }
}
/// 候选与持仓同尺度的放置价值：上传取蜂群预测与实测成绩较大者；其余分量沿用槽感知价值。
pub fn placement_value(mv: &ManagedView, w: &ScoringWeights, cutoff: f64, m: &MagicModel) -> f64 {
    let upload = predicted_upload_value(mv).max(upload_value(mv));
    w.w_up * upload
        + w.w_bonus * estimate_bonus_rate(mv, m) * slot_bonus_multiplier(mv, cutoff, m)
        + w.w_free * free_credit(mv)
        - w.w_sat * saturation_penalty(mv)
        - w.w_idle * idle_penalty(mv)
}

/// 候选与持仓同尺度的单位空间放置价值。
pub fn placement_value_per_gb(mv: &ManagedView, w: &ScoringWeights, cutoff: f64, m: &MagicModel) -> f64 {
    placement_value(mv, w, cutoff, m) / mv.size_gb.max(1e-6)
}


/// 槽感知的回收魔力价值:`bonus_value × slot_bonus_multiplier`。槽外非官方 → 趋 0。
pub fn bonus_value_slotted(mv: &ManagedView, cutoff: f64, m: &MagicModel) -> f64 {
    bonus_value(mv, m) * slot_bonus_multiplier(mv, cutoff, m)
}

/// 「下满后是否仍值得作为魔力种保留」判定(纯逻辑)——用于文件级优化决定能否对某上行种关闭高可用文件。
///
/// **不引入任何写死体积阈值**:复用既有账号级 50 槽机制(与准入/回收侧同源、同尺度),
/// 判据即「官方（即使不在 A 前 50 仍有 P）或落在基础 A 前 50 内(`slot_bonus_multiplier > floor`)」。
/// - `cutoff` 由调用方按全账号在管 + 非托管做种一起排名算出(`regular_slot_cutoff`);
/// - 槽未满(cutoff≤0)→ 恒 true(冷启动:每个下满的种都能吃魔力,不该关文件);
/// - 明显槽外(`base_bonus_contribution ≤ cutoff×SLOT_COLLAPSE_RATIO`)→ false,`SLOT_COLLAPSE_RATIO`
///   天然构成 fail-closed 安全裕度(须显著低于 cutoff 才判「绝无魔力前途」→ 才允许关文件)。
///
/// 用「稳态贡献 `S·rarity`」(不乘当前 time_factor)与 cutoff 同尺度比较:判定的是「下满并长期做种后」
/// 的稳态魔力潜力,故不应因种子当前年轻(time_factor 小)而误判其无前途。
pub fn magic_retainable(mv: &ManagedView, cutoff: f64, m: &MagicModel) -> bool {
    mv.official || slot_bonus_multiplier(mv, cutoff, m) > OUT_OF_SLOT_BONUS_FLOOR
}

/// 槽感知综合价值(回收用):同 `value`,但魔力项乘以槽感知乘子(槽外非官方魔力→0)。
pub fn value_slotted(mv: &ManagedView, w: &ScoringWeights, cutoff: f64, m: &MagicModel) -> f64 {
    w.w_up * upload_rate_norm(mv)
        + w.w_bonus * estimate_bonus_rate(mv, m) * slot_bonus_multiplier(mv, cutoff, m)
        + w.w_free * free_credit(mv)
        - w.w_sat * saturation_penalty(mv)
        - w.w_idle * idle_penalty(mv)
}

/// 槽感知单位空间收益(回收用)。
pub fn value_per_gb_slotted(mv: &ManagedView, w: &ScoringWeights, cutoff: f64, m: &MagicModel) -> f64 {
    value_slotted(mv, w, cutoff, m) / mv.size_gb.max(1e-6)
}

/// 连接集中度价值 [0,1):`sat(size_gb, CONC_HALF_GB)`。体积越大越"集中"(同等每GB价值下更省 peer 连接/队列槽)。
/// 仅用作回收时有价值 victim 间的**次级 tie-break**(每GB价值近似相等→优先保大种),不进主价值,绝不翻转真实价值差。
pub fn concentration_value(mv: &ManagedView) -> f64 {
    sat(mv.size_gb, CONC_HALF_GB)
}

/// 选"槽外零魔力零上传僵尸非官方"清理(纯逻辑):
/// 非官方 && 可回收(protected/HnR 守卫) && 槽感知乘子已坍缩到 floor(明显在 50 槽外、零魔力) &&
/// `upload_value < keep_upload`(在传的保住=保上行) && 做种时长 ≥ `protect_recent_secs`(护刚囤新种)。
/// 按(`upload_value` 升, `size` 降)排序 = 最死最大者先删(腾空间最快),截断 `max_prune`。
/// **不依赖容量压力**——即便下载器未满也清,专治 bonus_only 大盘僵尸堆积。
pub fn select_slot_prune(
    views: &[ManagedView],
    cutoff: f64,
    keep_upload: f64,
    protect_recent_secs: i64,
    allow_break_hnr: bool,
    max_prune: usize,
    m: &MagicModel,
) -> Vec<usize> {
    if max_prune == 0 {
        return vec![];
    }
    let mut elig: Vec<usize> = (0..views.len())
        .filter(|&i| {
            let mv = &views[i];
            !mv.official
                && reclaim_eligible(mv, allow_break_hnr)
                && slot_bonus_multiplier(mv, cutoff, m) <= OUT_OF_SLOT_BONUS_FLOOR + 1e-9
                && upload_value(mv) < keep_upload
                && !completed_recent(mv, protect_recent_secs)
        })
        .collect();
    elig.sort_by(|&a, &b| {
        upload_value(&views[a])
            .partial_cmp(&upload_value(&views[b]))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(views[b].size_bytes.cmp(&views[a].size_bytes))
    });
    elig.truncate(max_prune);
    elig
}
/// 使用精确槽成员清理；长度不匹配时 fail-closed，避免残缺快照导致批量误删。
pub fn select_slot_prune_exact(
    views: &[ManagedView],
    slot_members: &[bool],
    keep_upload: f64,
    protect_recent_secs: i64,
    allow_break_hnr: bool,
    max_prune: usize,
) -> Vec<usize> {
    if max_prune == 0 || slot_members.len() != views.len() {
        return vec![];
    }
    let mut elig: Vec<usize> = (0..views.len())
        .filter(|&i| {
            let mv = &views[i];
            !mv.official
                && !slot_members[i]
                && reclaim_eligible(mv, allow_break_hnr)
                && upload_value(mv) < keep_upload
                && !completed_recent(mv, protect_recent_secs)
        })
        .collect();
    elig.sort_by(|&a, &b| {
        upload_value(&views[a])
            .partial_cmp(&upload_value(&views[b]))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(views[b].size_bytes.cmp(&views[a].size_bytes))
    });
    elig.truncate(max_prune);
    elig
}


/// 选「冷种换热种」清理(纯逻辑,**仅上传导向下载器**用):把**当前无人下载(leechers==0)、
/// 历史几乎不产上传(upload_value < keep)、已做种够久(≥ protect_recent)**的冷种腾出,让位给
/// 正在被抢的热种。与 [`select_slot_prune`] 的区别:**不要求"槽外"**——即便种仍在 50 魔力槽内,
/// 只要它当前没人下、也不产上传,在**偏好上传**的盒上就该换掉(上传盒目标是喂满上行,而非死抱
/// "有魔力却没人下"的种);但改为要求 `leechers==0` 作为**更强的"无需求"证据**,避免误删仍有人下的种。
/// 非上传意图的官方种、受保护、H&R 未满足、刚囤新种一律排除；上传意图官方种允许参与轮换。
/// 按(`upload_value` 升, `size` 降)排序=最不产上传、
/// 最大者先删(腾位最快),截断 `max_prune`。**不依赖容量压力**(冷种即便未撑破 cap 也占着做种位/带宽)。
pub fn select_cold_rotation(
    views: &[ManagedView],
    idle_bps: u64,
    keep_upload: f64,
    protect_recent_secs: i64,
    allow_break_hnr: bool,
    max_prune: usize,
) -> Vec<usize> {
    if max_prune == 0 {
        return vec![];
    }
    let mut elig: Vec<usize> = (0..views.len())
        .filter(|&i| {
            let mv = &views[i];
            (!mv.official || mv.upload_intent)
                && reclaim_eligible(mv, allow_break_hnr)
                && mv.leechers == 0
                && mv.upload_speed <= idle_bps
                && upload_value(mv) < keep_upload
                && !completed_recent(mv, protect_recent_secs)
        })
        .collect();
    elig.sort_by(|&a, &b| {
        upload_value(&views[a])
            .partial_cmp(&upload_value(&views[b]))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(views[b].size_bytes.cmp(&views[a].size_bytes))
    });
    elig.truncate(max_prune);
    elig
}

/// 给一组种子按 `key`（值越大越好）赋名次：返回与 `views` 等长的名次数组（1=最高）。
fn rank_by(views: &[ManagedView], key: impl Fn(&ManagedView) -> f64) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..views.len()).collect();
    idx.sort_by(|&a, &b| key(&views[b]).partial_cmp(&key(&views[a])).unwrap_or(std::cmp::Ordering::Equal));
    let mut rank = vec![0usize; views.len()];
    for (r, &i) in idx.iter().enumerate() {
        rank[i] = r + 1;
    }
    rank
}

/// 「魔力保活」force-start 选种的「低上传」阈值（B/s）：上行速率 ≤ 此值视为**近似闲置**（易被下载器排队）。
/// 取 4 KiB/s 而非 0：滴流式上传（几百 B/s）实质仍是闲置，按 0 严格相等会漏掉它们。
pub const FORCE_SEED_IDLE_BPS: u64 = 4096;

fn has_force_seed_tag(v: &ManagedView) -> bool {
    v.site_extra.get("tags").and_then(|v| v.as_array())
        .map(|ts| ts.iter().any(|t| t.as_str() == Some(crate::model::tags::FORCED)))
        .unwrap_or(false)
}

/// 选「魔力保活」目标（纯逻辑）：在**低上传**(upload_speed ≤ idle)的在管做种里，按**单种绝对魔力贡献**
/// `estimate_bonus_rate` 降序取前 `n` 个，返回原始下标（保持名次序）。
/// 用绝对魔力（非每 GB）：force-start 槽位是**按种子**消耗的资源，目标是「每个槽位保住最多魔力」，
/// 故大/冷/官方（绝对魔力最高）优先。已有保活种不会因为保活成功带来上传而马上被踢掉。
/// 调用方须已过滤为「已完成 + autopt 托管 + 不该暂停」的种子。
pub fn select_force_seed(views: &[ManagedView], n: usize, m: &MagicModel) -> Vec<usize> {
    if n == 0 {
        return vec![];
    }
    let mut elig: Vec<usize> = (0..views.len())
        .filter(|&i| views[i].upload_speed <= FORCE_SEED_IDLE_BPS
            || has_force_seed_tag(&views[i]))
        .collect();
    let keep_value = |v: &ManagedView| estimate_bonus_rate(v, m) * if has_force_seed_tag(v) { 1.2 } else { 1.0 };
    elig.sort_by(|&a, &b| {
        keep_value(&views[b])
            .partial_cmp(&keep_value(&views[a]))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(views[b].size_bytes.cmp(&views[a].size_bytes))
            .then(views[a].info_hash.cmp(&views[b].info_hash))
    });
    elig.truncate(n);
    elig
}

/// 双排行回收选择（纯逻辑）：对在管种子按 `upload_value`/`bonus_value` 各自排名，
/// `keep_rank = min(两名次)`（在任一维度靠前即被保护）；从**不受保护且不违反 H&R** 的种子里，
/// 按 `keep_rank` **从大到小**（两榜都靠后=二者皆低者最先）累计移除，直到腾够 `need` 字节。
/// **不参与账号偏好**。`use_upload`/`use_bonus`：某档归 0 时禁用对应维度（只按另一维度排）。
/// 返回待删原始下标（保持移除顺序）。
pub fn select_reclaim(
    views: &[ManagedView],
    need: u64,
    allow_break_hnr: bool,
    use_upload: bool,
    use_bonus: bool,
    bonus_cutoff: f64,
    m: &MagicModel,
) -> Vec<usize> {
    if need == 0 {
        return vec![];
    }
    let up_rank = rank_by(views, upload_value);
    // 槽感知:槽外非官方魔力价值坍缩→ bn_rank 垫底;若又零上传则 keep_rank 垫底 → 最先删。
    // `bonus_cutoff=0` 时 slot_bonus_multiplier 恒 1 → 与旧 bonus_value 完全一致(向后兼容)。
    let bn_rank = rank_by(views, |v| bonus_value_slotted(v, bonus_cutoff, m));
    let keep_rank = |i: usize| -> usize {
        match (use_upload, use_bonus) {
            (true, false) => up_rank[i],
            (false, true) => bn_rank[i],
            _ => up_rank[i].min(bn_rank[i]),
        }
    };
    // 排序器:keep_rank 降序（最该删的在前）；同名次按体积降序（次级用大小，少删几个）。
    let sort_elig = |elig: &mut Vec<usize>| {
        elig.sort_by(|&a, &b| {
            keep_rank(b)
                .cmp(&keep_rank(a))
                .then(views[b].size_bytes.cmp(&views[a].size_bytes))
        });
    };
    // **官方种保护(主动回收)**:官方额外 P 池不受 50 上限、永久产魔力,更值得保留 → **先只删普通(非官方)种**,
    // 仅当删尽合格普通种仍腾不够 `need` 时,才把官方种作为**最后手段**并入继续删(保持同样排序)。
    let eligible = |i: &usize| reclaim_eligible(&views[*i], allow_break_hnr);
    let mut regulars: Vec<usize> = (0..views.len()).filter(|i| eligible(i) && !views[*i].official).collect();
    let mut officials: Vec<usize> = (0..views.len()).filter(|i| eligible(i) && views[*i].official).collect();
    sort_elig(&mut regulars);
    sort_elig(&mut officials);
    let order: Vec<usize> = regulars.into_iter().chain(officials).collect();
    let mut freed = 0u64;
    let mut out = vec![];
    for i in order {
        if freed >= need {
            break;
        }
        freed += views[i].size_bytes;
        out.push(i);
    }
    out
}

/// 完成后回收免死窗(秒)：**刚下完**的种给 6h 宽限证明上传价值，再谈被换出/清理。
/// 与 `ZOMBIE_PROTECT_RECENT_SECS` 同族；官方囤种另有 3 天 `HOARD_PROTECT_RECENT_SECS`。
pub const EVICT_PROTECT_RECENT_SECS: i64 = 21_600; // 6 小时

/// 完成宽限用完成后的墙钟年龄；H&R 仍独立使用实际累计做种秒数。
pub fn completed_recent(mv: &ManagedView, window: i64) -> bool {
    mv.completed_age_secs.unwrap_or(mv.seeding_secs) < window
}

/// 是否可作为回收候选（保护 / HnR / 下载中 / 新完成 守卫）。所有回收路径（主动回收、清僵尸、
/// 冷种轮替、被动以旧换新）的共同咽喉。
///
/// 下载保护（2026-07 修复「删加死循环」）：
/// - **仍在活跃下载**（progress<1 且未被 autopt 停载）→ 绝不做 victim。删半成品=白下已下字节
///   （72h 曾白下 305GiB）；下不动的交死种检测专管，回收永不撕毁进行中的下载。
/// - **已被停载的未完成种**（THROTTLED/暂停）仍可回收——付费止损与免费到期清理依赖此路径。
/// - **刚完成**（progress≥1 且做种 < 6h）→ 免死，给新种时间证明上传价值（qBit 对未完成种
///   seeding_time=0，故此条必须带 progress≥1 前置，否则会把停载种也挡死）。
pub fn reclaim_eligible(mv: &ManagedView, allow_break_hnr: bool) -> bool {
    if mv.protected {
        return false;
    }
    let state = mv.state.to_ascii_lowercase();
    if state.starts_with("checking") || state.starts_with("moving") || state == "allocating" {
        return false;
    }
    if mv.progress < 1.0 && !mv.download_halted {
        return false; // 活跃下载中：绝不删半成品
    }
    if mv.progress >= 1.0 && completed_recent(mv, EVICT_PROTECT_RECENT_SECS) {
        return false; // 刚下完：完成宽限
    }
    mv.hnr_satisfied || allow_break_hnr
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Discount;
    use std::collections::BTreeMap;

    /// 测试统一用 m-team 标定（= 历史硬编码值），断言数值与解耦前逐位一致。
    fn mm() -> MagicModel {
        MagicModel::mteam()
    }

    fn mv(size_gb: f64, up_speed: u64, seeders: u64, leechers: u64, free: bool) -> ManagedView {
        ManagedView {
            site_id: "mteam".into(),
            torrent_id: "1".into(),
            info_hash: "h".into(),
            name: "n".into(),
            size_bytes: (size_gb * 1_073_741_824.0) as u64,
            size_gb,
            save_path: "/d".into(),
            state: "seeding".into(),
            uploaded_bytes: 0,
            ratio: 1.0,
            upload_speed: up_speed,
            seeding_secs: 100_000,
            completed_age_secs: None,
        added_at: 0,
            idle_secs: 0,
            min_seed_secs: 0,
            target_ratio: 0.0,
            hnr_satisfied: true,
            protected: false,
            discount: if free { Discount::Free } else { Discount::Normal },
            is_free: free,
            free_remaining_secs: if free { 9999 } else { 0 },
            seeders,
            leechers,
            upload_per_gb: 0.0,
            upload_intent: false,
            bonus_intent: false,
            official: false,
            age_secs: 0,
            magic_eligible: true,
            progress: 1.0,
            download_halted: false,
            site_extra: BTreeMap::new(),
        }
    }

    #[test]
    fn objective_default_balanced() {
        assert_eq!(Objective::default(), Objective::Balanced);
    }

    #[test]
    fn reclaim_protects_active_download_and_fresh_completion() {
        // 活跃下载中（未完成、未停载）→ 绝不做 victim（删加死循环修复的核心）。
        let mut downloading = mv(100.0, 0, 5, 40, true);
        downloading.progress = 0.3;
        downloading.download_halted = false;
        downloading.seeding_secs = 0;
        assert!(!reclaim_eligible(&downloading, true), "下载中的半成品绝不可回收");
        // 已停载的未完成种（付费止损/免费到期）→ 仍可回收（否则永久泄漏）。
        let mut halted = downloading.clone();
        halted.download_halted = true;
        assert!(reclaim_eligible(&halted, true), "停载未完成种必须可回收");
        // 刚完成（<6h）→ 完成宽限免死。
        let mut fresh_done = mv(100.0, 0, 5, 40, true);
        fresh_done.seeding_secs = 3600;
        assert!(!reclaim_eligible(&fresh_done, true));
        // 完成且过宽限 → 照常可回收。
        let mut aged_done = mv(100.0, 0, 5, 40, true);
        aged_done.seeding_secs = EVICT_PROTECT_RECENT_SECS + 1;
        assert!(reclaim_eligible(&aged_done, true));
    }

    #[test]
    fn zero_seeder_candidate_scores_zero_upload() {
        // 实证修复：0 完整源=传不出任何数据，上传预期与上传潜力都应为 0（终结"0 源满分"）。
        let no_src = mv(133.0, 0, 0, 39, true);
        assert_eq!(predicted_upload_value(&no_src), 0.0);
        assert_eq!(upload_potential(&no_src), 0.0);
        // 甜点区（s=3~20、高 leechers）应显著高于 s=1。
        let sweet = mv(50.0, 0, 5, 40, true);
        let low = mv(50.0, 0, 1, 40, true);
        assert!(predicted_upload_value(&sweet) > predicted_upload_value(&low));
    }

    #[test]
    fn higher_upload_scores_higher_under_max_upload() {
        let w = Objective::MaxUpload.weights();
        let slow = mv(5.0, 0, 2, 1, false);
        let fast = mv(5.0, 10 * 1_048_576, 2, 1, false);
        assert!(value(&fast, &w, &mm()) > value(&slow, &w, &mm()));
    }

    #[test]
    fn bonus_rate_favours_large_rare() {
        let big_rare = mv(50.0, 0, 1, 0, false);
        let small_common = mv(1.0, 0, 30, 0, false);
        assert!(estimate_bonus_rate(&big_rare, &mm()) > estimate_bonus_rate(&small_common, &mm()));
    }

    #[test]
    fn reclaim_protects_high_in_either_dimension() {
        // A: 高上行(在传)、低魔力(小热门)；B: 低上行、高魔力(大冷门)；C: 二者皆低(小热门零上传)。
        let mut a = mv(2.0, 20 * 1_048_576, 50, 30, false); // upspeed 高 → upload_value 高
        a.info_hash = "a".into();
        let mut b = mv(80.0, 0, 1, 0, false); // 大体积冷门 → bonus_value 高
        b.info_hash = "b".into();
        let mut c = mv(2.0, 0, 50, 0, false); // 小、热门(不稀缺)、零上传 → 二者皆低
        c.info_hash = "c".into();
        let views = vec![a, b, c];
        // 需要腾 1GB → 只删一个，应是 C（二者皆低）。
        let del = select_reclaim(&views, 1_073_741_824, false, true, true, 0.0, &mm());
        assert_eq!(del.len(), 1);
        assert_eq!(views[del[0]].info_hash, "c", "应优先删二者皆低的 C");
    }

    #[test]
    fn reclaim_dimension_disable_uses_only_other() {
        // 禁用上行维度后，仅按魔力价值排：删魔力最低者。
        let big_cold = mv(80.0, 0, 1, 0, false); // 高魔力
        let small_hot = mv(2.0, 50 * 1_048_576, 50, 50, false); // 低魔力但高上行
        let views = vec![big_cold, small_hot];
        // use_bonus only → 删魔力低的 small_hot（尽管它上行高）。
        let del = select_reclaim(&views, 1_073_741_824, false, false, true, 0.0, &mm());
        assert_eq!(del.len(), 1);
        assert!((views[del[0]].size_gb - 2.0).abs() < 1e-6, "应删魔力低的小种");
    }

    #[test]
    fn upload_potential_gate() {
        // 无人下载 → 0；又热又大 + 2xfree → 远超门槛；普通小冷种 → 低于门槛。
        let no_demand = mv(100.0, 0, 5, 0, true);
        assert_eq!(upload_potential(&no_demand), 0.0);

        let mut hot_big_2x = mv(100.0, 0, 5, 40, true);
        hot_big_2x.discount = Discount::Free2x;
        assert!(upload_potential(&hot_big_2x) >= HIGH_UPLOAD_POTENTIAL);

        let small_lukewarm = mv(8.0, 0, 5, 3, true); // 普通 free、3 下载者、8GB
        assert!(upload_potential(&small_lukewarm) < HIGH_UPLOAD_POTENTIAL);

        // 体积/折扣相同，下载者越多上传潜力越高。
        let few = mv(50.0, 0, 5, 2, true);
        let many = mv(50.0, 0, 5, 40, true);
        assert!(upload_potential(&many) > upload_potential(&few));

        // 标定：很热的大体积普通 free（~47GB、100 下载者）应过门槛；
        // 但同体积仅 30 下载者的普通 free 不算「非常高」，不应过门槛。
        let hot_big_free = mv(47.0, 0, 8, 100, true);
        assert!(upload_potential(&hot_big_free) >= HIGH_UPLOAD_POTENTIAL);
        let warm_big_free = mv(47.0, 0, 8, 30, true);
        assert!(upload_potential(&warm_big_free) < HIGH_UPLOAD_POTENTIAL);
    }

    #[test]
    fn rarity_matches_mteam_values() {
        // m-team 官方：独种 ≈ 2.414，7 人 ≈ 1.14，13+ 趋近 1（原语现由 MagicModel 提供）。
        let m = mm();
        assert!((m.rarity(1) - 2.4142).abs() < 0.001);
        assert!((m.rarity(7) - 1.1414).abs() < 0.001);
        assert!(m.rarity(20) < 1.05);
        // 未知做种数(0) 按独种处理，绝不超过独种（修复 rarity(0)>rarity(1) 反常）。
        assert_eq!(m.rarity(0), m.rarity(1));
    }

    #[test]
    fn bonus_is_linear_in_size_for_base() {
        // 基础做种值线性于体积：100GB 贡献 ≈ 10× 10GB（同稀缺）
        let a = estimate_bonus_rate(&mv(10.0, 0, 5, 0, false), &mm());
        let b = estimate_bonus_rate(&mv(100.0, 0, 5, 0, false), &mm());
        assert!((b / a - 10.0).abs() < 0.01);
    }

    #[test]
    fn official_bonus_is_superlinear_in_size() {
        // m-team 官方池使用 S^1.5：同体积官方种的内层贡献高于线性的普通种。
        let mut off = mv(100.0, 0, 5, 0, false);
        off.official = true;
        let plain = mv(100.0, 0, 5, 0, false);
        assert!(estimate_bonus_rate(&off, &mm()) > estimate_bonus_rate(&plain, &mm()));
        // 100GB 时 S^1.5 / S = sqrt(100) = 10。
        assert!(
            (estimate_bonus_rate(&off, &mm()) / estimate_bonus_rate(&plain, &mm()) - 10.0).abs()
                < 1e-9
        );
        // 官方 1TB 的每 GB 内层贡献高于官方 100GB，驱动容量满时自然以大换小。
        let mut big = mv(1024.0, 0, 5, 0, false);
        big.official = true;
        let per_gb_big = estimate_bonus_rate(&big, &mm()) / big.size_gb;
        let per_gb_small = estimate_bonus_rate(&off, &mm()) / off.size_gb;
        assert!(per_gb_big > per_gb_small);
    }

    #[test]
    fn full_formula_matches_official_portfolio_examples() {
        let mut one_big = mv(100.0, 0, 1_000, 0, false);
        one_big.official = true;
        let big = magic_breakdown(&[one_big], &mm());
        assert!((big.official_percent - 1000.0_f64.sqrt()).abs() < 1e-6);

        let mut one_small = mv(1.0, 0, 1_000, 0, false);
        one_small.official = true;
        let hundred_small: Vec<ManagedView> = (0..100)
            .map(|i| {
                let mut v = one_small.clone();
                v.torrent_id = format!("small-{i}");
                v.info_hash = format!("hash-{i}");
                v
            })
            .collect();
        let small = magic_breakdown(&hundred_small, &mm());
        assert!((small.official_percent - 10.0).abs() < 1e-6);
        assert!(big.official_percent > small.official_percent);
        assert!(big.hourly > small.hourly);
    }

    #[test]
    fn full_formula_counts_the_same_account_torrent_once() {
        let mut original = mv(100.0, 0, 5, 0, false);
        original.official = true;
        original.site_id = "mteam".into();
        original.torrent_id = "42".into();
        let mut duplicate = original.clone();
        duplicate.info_hash = "another-client-copy".into();
        assert_eq!(
            magic_breakdown(std::slice::from_ref(&original), &mm()),
            magic_breakdown(&[original, duplicate], &mm()),
            "同账号同 tid 在多个下载器做种不能重复计魔力"
        );
    }

    #[test]
    fn candidate_prefers_large_over_small_same_efficiency() {
        // 集中优于分散：同稀缺/免费下，大种候选评分更高
        let w = Objective::Balanced.weights();
        let big = mv(100.0, 0, 5, 10, true);
        let small = mv(5.0, 0, 5, 10, true);
        assert!(candidate_score(&big, &w, &mm()) > candidate_score(&small, &w, &mm()));
    }

    #[test]
    fn candidate_official_outranks_plain() {
        let w = Objective::Balanced.weights();
        let mut off = mv(50.0, 0, 5, 10, true);
        off.official = true;
        let plain = mv(50.0, 0, 5, 10, true);
        assert!(candidate_score(&off, &w, &mm()) > candidate_score(&plain, &w, &mm()));
    }

    #[test]
    fn official_sacrifice_is_strict() {
        // 删官方保普通:硬条件普通槽未满 + 普通稳态每GB > 官方每GB×裕度。
        let mut o = mv(20.0, 0, 30, 0, false); // 老官方,做种多→rarity≈1
        o.official = true;
        let o_vpg = estimate_bonus_rate(&o, &mm()) / o.size_gb;
        // 槽满 → 永不删官方(即便普通价值极高)。
        assert!(!should_sacrifice_official(&o, 999.0, 50, 50, &mm()));
        // 槽未满 + 普通稳态每GB 未达官方×1.5 → 不删。
        assert!(!should_sacrifice_official(&o, o_vpg * 1.2, 10, 50, &mm()));
        // 槽未满 + 普通稳态每GB 显著超过(>×1.5) → 才允许删。
        assert!(should_sacrifice_official(&o, o_vpg * 1.6, 10, 50, &mm()));
        // 稳态折扣:做种多的普通红利蒸发(decay 小→趋 1)。
        assert!(steady_regular_vpg(1, 0.0, &mm()) <= 1.0 + 1e-9); // 完全蒸发
        assert!(steady_regular_vpg(1, 1.0, &mm()) > 2.0); // 不衰减=独种全红利
    }

    #[test]
    fn reclaim_guard_protects_official_unless_strict() {
        let mut o = mv(20.0, 0, 30, 0, false);
        o.official = true;
        let o_vpg = estimate_bonus_rate(&o, &mm()) / o.size_gb;
        // 默认(普通价值不够/槽满)官方受保护、不可回收。
        assert!(!reclaim_eligible_guarded(&o, false, o_vpg, 50, 50, &mm())); // 槽满
        assert!(!reclaim_eligible_guarded(&o, false, o_vpg * 1.2, 10, 50, &mm())); // 不够苛刻
        assert!(reclaim_eligible_guarded(&o, false, o_vpg * 1.6, 10, 50, &mm())); // 满足苛刻条件
        // 普通种照常可回收(不受官方闸影响)。
        let plain = mv(20.0, 0, 30, 0, false);
        assert!(reclaim_eligible_guarded(&plain, false, 0.0, 50, 50, &mm()));
        // protected 官方种始终排除。
        let mut p = o.clone();
        p.protected = true;
        assert!(!reclaim_eligible_guarded(&p, false, o_vpg * 10.0, 0, 50, &mm()));
    }

    #[test]
    fn time_factor_penalizes_new_not_old() {
        let week = 7 * 86_400;
        let m = mm();
        assert_eq!(m.time_factor(0), 1.0); // 未知种龄 → 视为成熟,不惩罚
        assert!(m.time_factor(week) < 0.6); // 1 周龄 ≈ 0.44
        assert!((m.time_factor(4 * week) - 0.9).abs() < 0.02); // 4 周 ≈ 0.9
        assert!(m.time_factor(12 * week) > 0.99); // 12 周后 ≈ 1
        // 新种魔力被压低、老种(或未知=成熟)不变。
        let mut new = mv(50.0, 0, 5, 0, false);
        new.age_secs = week;
        let old = mv(50.0, 0, 5, 0, false); // age_secs=0 → tf=1
        assert!(estimate_bonus_rate(&new, &m) < estimate_bonus_rate(&old, &m));
    }

    #[test]
    fn select_reclaim_deletes_regular_before_official() {
        // 主动回收:先删普通种,官方种作最后手段。need 仅够删 1 个 → 删普通,留官方,即便官方每GB更低。
        let plain = mv(10.0, 0, 1, 0, false); // 高 rarity 普通(每GB高)
        let mut off = mv(10.0, 0, 30, 0, false); // 低 rarity 官方(每GB低)
        off.official = true;
        let views = vec![off, plain]; // idx0=官方(低每GB), idx1=普通(高每GB)
        let need = 10 * 1_073_741_824; // 删 1 个的量
        let del = select_reclaim(&views, need, false, false, true, 0.0, &mm());
        assert_eq!(del, vec![1], "应先删普通种(idx1),保护官方种(idx0)");
        // 普通种不够腾时,官方作最后手段并入。
        let del2 = select_reclaim(&views, 20 * 1_073_741_824, false, false, true, 0.0, &mm());
        assert_eq!(del2, vec![1, 0], "普通腾不够 → 官方最后手段");
    }

    #[test]
    fn protected_and_hnr_excluded() {
        let mut p = mv(1.0, 0, 1, 0, false);
        p.protected = true;
        let mut h = mv(1.0, 0, 1, 0, false);
        h.hnr_satisfied = false;
        let ok = mv(1.0, 0, 1, 0, false);
        assert!(!reclaim_eligible(&p, false)); // protected 永不回收
        assert!(!reclaim_eligible(&h, false)); // 未满足 HnR 不回收
        assert!(reclaim_eligible(&ok, false)); // 正常可回收
        assert!(reclaim_eligible(&h, true)); // 允许突破 HnR 后 h 进入
        assert!(!reclaim_eligible(&p, true)); // protected 仍排除
    }

    #[test]
    fn candidate_more_leechers_scores_higher() {
        // 上传量预期：等待者越多越值得下
        let w = Objective::Balanced.weights();
        let hot = mv(5.0, 0, 3, 50, true);
        let cold = mv(5.0, 0, 3, 1, true);
        assert!(candidate_score(&hot, &w, &mm()) > candidate_score(&cold, &w, &mm()));
    }

    #[test]
    fn candidate_fewer_seeders_scores_higher_for_upload() {
        // 同样的下载需求下，做种竞争者越少→你能上传得越多→评分更高（上行核心变量）。
        let w = Objective::MaxUpload.weights();
        let low_comp = mv(20.0, 0, 1, 30, true); // 1 个做种、30 人下载
        let high_comp = mv(20.0, 0, 40, 30, true); // 40 个做种、30 人下载
        assert!(candidate_score(&low_comp, &w, &mm()) > candidate_score(&high_comp, &w, &mm()));
        // 竞争因子标定：独种≈1.0、10 人≈0.5。
        assert!((swarm_competition(0) - 1.0).abs() < 1e-9);
        assert!((swarm_competition(10) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn candidate_2xfree_beats_free() {
        let w = Objective::Balanced.weights();
        let mut twox = mv(20.0, 0, 5, 10, true);
        twox.discount = Discount::Free2x;
        let free = mv(20.0, 0, 5, 10, true);
        assert!(candidate_score(&twox, &w, &mm()) > candidate_score(&free, &w, &mm()));
    }

    #[test]
    fn candidate_free_beats_paid_under_balanced() {
        let w = Objective::Balanced.weights();
        let free = mv(20.0, 0, 5, 10, true);
        let paid = mv(20.0, 0, 5, 10, false);
        assert!(candidate_score(&free, &w, &mm()) > candidate_score(&paid, &w, &mm()));
    }

    #[test]
    fn candidate_longer_free_window_scores_higher() {
        let w = Objective::Balanced.weights();
        let mut long = mv(20.0, 0, 5, 10, true);
        long.free_remaining_secs = 7 * 86_400;
        let mut short = mv(20.0, 0, 5, 10, true);
        short.free_remaining_secs = 3600;
        assert!(candidate_score(&long, &w, &mm()) > candidate_score(&short, &w, &mm()));
    }

    #[test]
    fn force_seed_picks_top_n_by_magic_among_idle() {
        // 全部低上传(up=0)；大体积魔力更高 → 取前 2 = 最大的两个。
        let views = vec![mv(10.0, 0, 5, 0, false), mv(100.0, 0, 5, 0, false), mv(50.0, 0, 5, 0, false)];
        let pick = select_force_seed(&views, 2, &mm());
        assert_eq!(pick, vec![1, 2], "按绝对魔力(体积)降序取前2: idx1(100G), idx2(50G)");
    }

    #[test]
    fn force_seed_excludes_active_uploaders() {
        // idx0 巨大但正在上传(up>0)→排除；idx1 闲置→入选。
        let views = vec![mv(200.0, 5_000_000, 5, 0, false), mv(20.0, 0, 5, 0, false)];
        assert_eq!(select_force_seed(&views, 5, &mm()), vec![1]);
    }

    #[test]
    fn force_seed_keeps_existing_producer_and_requires_clear_improvement() {
        let mut existing = mv(100.0, 100_000, 5, 10, true);
        existing.site_extra.insert("tags".into(), serde_json::json!([crate::model::tags::FORCED]));
        let newcomer = mv(110.0, 0, 5, 10, true);
        assert_eq!(select_force_seed(&[existing.clone(), newcomer], 1, &mm()), vec![0]);
        let much_better = mv(150.0, 0, 5, 10, true);
        assert_eq!(select_force_seed(&[existing, much_better], 1, &mm()), vec![1]);
    }

    #[test]
    fn force_seed_prefers_official_and_colder() {
        let mut off = mv(20.0, 0, 5, 0, false); off.official = true;
        let plain = mv(20.0, 0, 5, 0, false);
        let views = vec![plain, off];
        assert_eq!(select_force_seed(&views, 1, &mm()), vec![1], "官方种绝对魔力更高(超线性)");
        let cold = mv(20.0, 0, 1, 0, false);
        let hot = mv(20.0, 0, 30, 0, false);
        let v2 = vec![hot, cold];
        assert_eq!(select_force_seed(&v2, 1, &mm()), vec![1], "更冷门(rarity高)魔力更高");
    }

    #[test]
    fn force_seed_n_zero_and_overflow() {
        let views = vec![mv(10.0, 0, 5, 0, false), mv(20.0, 5_000_000, 5, 0, false)];
        assert!(select_force_seed(&views, 0, &mm()).is_empty(), "n=0 → 空");
        assert_eq!(select_force_seed(&views, 100, &mm()), vec![0], "n超量 → 只返回闲置的那个");
    }

    // ===================== 账号级 50 槽感知 =====================

    #[test]
    fn slot_cutoff_and_multiplier() {
        // 3 非官方,base=size·rarity(做种多→rarity≈1)。slot_cap=2,nonmanaged=0 → visible=2 → cutoff=第2名。
        let a = mv(100.0, 0, 30, 0, false); // base≈100
        let b = mv(50.0, 0, 30, 0, false); // ≈50
        let c = mv(10.0, 0, 30, 0, false); // ≈10
        let views = vec![a.clone(), b.clone(), c.clone()];
        let cutoff = regular_slot_cutoff(&views, 2, 0, &mm());
        assert!((cutoff - base_bonus_contribution(&b, &mm())).abs() < 1e-6, "cutoff=第2名(=b)");
        assert!((slot_bonus_multiplier(&a, cutoff, &mm()) - 1.0).abs() < 1e-9, "a 在槽内→1");
        assert!(slot_bonus_multiplier(&c, cutoff, &mm()) <= OUT_OF_SLOT_BONUS_FLOOR + 1e-9, "c 槽外→floor");
        let mut off = c.clone();
        off.official = true;
        assert!((slot_bonus_multiplier(&off, cutoff, &mm()) - 1.0).abs() < 1e-9, "官方恒不坍缩");
    }

    #[test]
    fn slot_cutoff_edge_cases() {
        let views = vec![mv(10.0, 0, 30, 0, false)];
        assert_eq!(regular_slot_cutoff(&views, 50, 0, &mm()), 0.0, "槽未满→0 不坍缩");
        assert!(regular_slot_cutoff(&views, 50, 50, &mm()).is_infinite(), "非托管占满→+∞ 全坍缩");
        assert!((slot_bonus_multiplier(&views[0], 0.0, &mm()) - 1.0).abs() < 1e-9, "cutoff=0 恒1");
        assert_eq!(slot_bonus_multiplier(&views[0], f64::INFINITY, &mm()), OUT_OF_SLOT_BONUS_FLOOR, "cutoff=∞→floor");
        // 官方也参与基础 A 前 50：visible=1 时应由贡献更高的官方占据基础名额。
        let mut o = mv(999.0, 0, 1, 0, false);
        o.official = true;
        let reg = mv(10.0, 0, 30, 0, false);
        let mixed = vec![o.clone(), reg];
        let c = regular_slot_cutoff(&mixed, 1, 0, &mm());
        assert!(
            (c - base_bonus_contribution(&o, &mm())).abs() < 1e-6,
            "官方应参与基础 A 的前 50"
        );
    }

    #[test]
    fn partial_torrent_produces_zero_magic() {
        // magic_eligible=false（关了高可用文件的 partial 上行种）→ 魔力估值/基础贡献一律 0。
        let mut mvp = mv(100.0, 0, 1, 0, false); // 大且稀缺,本应高魔力
        assert!(estimate_bonus_rate(&mvp, &mm()) > 0.0 && base_bonus_contribution(&mvp, &mm()) > 0.0);
        mvp.magic_eligible = false;
        assert_eq!(estimate_bonus_rate(&mvp, &mm()), 0.0, "partial 恒 0 魔力速率");
        assert_eq!(base_bonus_contribution(&mvp, &mm()), 0.0, "partial 不占魔力槽");
        assert_eq!(bonus_value(&mvp, &mm()), 0.0, "partial 回收魔力价值为 0");
    }

    #[test]
    fn magic_retainable_reuses_slots() {
        // 与 slot_cutoff_and_multiplier 同构:a 在槽内→可留、c 槽外→不可留(允许关文件)。
        let a = mv(100.0, 0, 30, 0, false);
        let b = mv(50.0, 0, 30, 0, false);
        let c = mv(10.0, 0, 30, 0, false);
        let cutoff = regular_slot_cutoff(&[a.clone(), b.clone(), c.clone()], 2, 0, &mm());
        assert!(magic_retainable(&a, cutoff, &mm()), "槽内非官方→可留魔力");
        assert!(!magic_retainable(&c, cutoff, &mm()), "明显槽外非官方→无魔力前途(可关文件)");
        // 官方恒可留(槽无限),即便体积很小。
        let mut off = c.clone();
        off.official = true;
        assert!(magic_retainable(&off, cutoff, &mm()), "官方恒可留");
        // 冷启动:槽未满(cutoff=0)→ 任何种都判可留(不关文件)。
        assert!(magic_retainable(&c, 0.0, &mm()), "槽未满→冷启动不关文件");
    }

    #[test]
    fn bonus_value_slotted_collapses_out_of_slot() {
        let big_in = mv(100.0, 0, 30, 0, false);
        let small_out = mv(10.0, 0, 30, 0, false);
        let cutoff = 50.0;
        assert!((bonus_value_slotted(&big_in, cutoff, &mm()) - bonus_value(&big_in, &mm())).abs() < 1e-9, "槽内不变");
        assert!(bonus_value_slotted(&small_out, cutoff, &mm()) <= 1e-9, "槽外坍缩到 0");
        // cutoff=0 向后兼容:与旧 bonus_value 完全一致。
        assert!((bonus_value_slotted(&small_out, 0.0, &mm()) - bonus_value(&small_out, &mm())).abs() < 1e-9);
    }

    #[test]
    fn value_per_gb_slotted_drops_for_zombie() {
        let cutoff = 50.0;
        let in_slot = mv(100.0, 0, 30, 0, false);
        let out_slot = mv(10.0, 0, 30, 0, false); // 同 30 做种、零上传,仅体积小→槽外
        let w = Objective::Balanced.weights();
        assert!(
            value_per_gb_slotted(&out_slot, &w, cutoff, &mm()) < value_per_gb_slotted(&in_slot, &w, cutoff, &mm()),
            "槽外僵尸每GB价值显著低"
        );
    }

    #[test]
    fn select_slot_prune_targets_zombies_only() {
        let cutoff = 50.0;
        let mut zombie = mv(10.0, 0, 30, 0, false); // out-of-slot、零上传、老种
        zombie.info_hash = "z".into();
        zombie.seeding_secs = 400_000; // > 3 天
        let mut uploading = mv(10.0, 5 * 1_048_576, 30, 20, false); // out 但在传 → 保住
        uploading.info_hash = "u".into();
        uploading.seeding_secs = 400_000;
        let in_slot = mv(100.0, 0, 30, 0, false); // in-slot → 不删
        let mut off = mv(10.0, 0, 30, 0, false); // 官方 → 不删
        off.official = true;
        off.seeding_secs = 400_000;
        let mut fresh = mv(10.0, 0, 30, 0, false); // 新囤(<3d)→ 免死
        fresh.info_hash = "f".into();
        fresh.seeding_secs = 1000;
        let views = vec![zombie, uploading, in_slot, off, fresh];
        let picked = select_slot_prune(&views, cutoff, ZOMBIE_UPLOAD_KEEP, ZOMBIE_PROTECT_RECENT_SECS, false, 10, &mm());
        assert_eq!(picked, vec![0], "只删 out-of-slot 零上传老非官方僵尸");
        // cutoff=0(槽未满)→ 无坍缩 → 一个都不清。
        assert!(select_slot_prune(&views, 0.0, ZOMBIE_UPLOAD_KEEP, ZOMBIE_PROTECT_RECENT_SECS, false, 10, &mm()).is_empty());
        // max_prune=0 → 空。
        assert!(select_slot_prune(&views, cutoff, ZOMBIE_UPLOAD_KEEP, ZOMBIE_PROTECT_RECENT_SECS, false, 0, &mm()).is_empty());
    }

    #[test]
    fn select_cold_rotation_targets_no_demand_low_upload() {
        // 冷种:无人下(leechers==0)、不上传、老种 → 删(即便在魔力槽内也删,本函数不看槽)。
        let cold = mv(50.0, 0, 30, 0, false); // up=0, leechers=0, seeding=100k>6h, upload_value=0<0.1
        // 有 leecher(仍有人下)→ 保住,哪怕当前没在传(这正是与 slot_prune 的关键区别:强"无需求"证据)。
        let leeched = mv(50.0, 0, 30, 5, false);
        // 正在上传 → upload_value 高 → 保住。
        let uploading = mv(50.0, 5 * 1_048_576, 30, 0, false);
        // 官方 → 保住。
        let mut off = mv(50.0, 0, 30, 0, false);
        off.official = true;
        // 刚囤新种(<6h)→ 免死。
        let mut fresh = mv(50.0, 0, 30, 0, false);
        fresh.seeding_secs = 1000;
        // 受 H&R 保护(未满足且不允许破)→ 保住。
        let mut hnr = mv(50.0, 0, 30, 0, false);
        hnr.hnr_satisfied = false;
        let views = vec![cold, leeched, uploading, off, fresh, hnr];
        let picked = select_cold_rotation(
            &views, FORCE_SEED_IDLE_BPS, ZOMBIE_UPLOAD_KEEP, ZOMBIE_PROTECT_RECENT_SECS, false, 10,
        );
        assert_eq!(picked, vec![0], "只删无人下+不上传+老种的冷种;有leecher/在传/官方/新种/HnR 全保住");
        // max_prune 封顶。
        assert!(select_cold_rotation(
            &views, FORCE_SEED_IDLE_BPS, ZOMBIE_UPLOAD_KEEP, ZOMBIE_PROTECT_RECENT_SECS, false, 0,
        ).is_empty());
        // 允许破 H&R → hnr 种也进入候选(与 cold 一起,按 upload_value 升+size 降序)。
        let picked2 = select_cold_rotation(
            &views, FORCE_SEED_IDLE_BPS, ZOMBIE_UPLOAD_KEEP, ZOMBIE_PROTECT_RECENT_SECS, true, 10,
        );
        assert!(picked2.contains(&0) && picked2.contains(&5) && picked2.len() == 2, "破HnR后 cold+hnr 都删");
    }

    #[test]
    fn concentration_prefers_big() {
        assert!(concentration_value(&mv(100.0, 0, 5, 0, false)) > concentration_value(&mv(10.0, 0, 5, 0, false)));
        assert!((concentration_value(&mv(40.0, 0, 5, 0, false)) - 0.5).abs() < 0.01);
    }
    #[test]
    fn exact_slot_members_enforce_cardinality_and_stable_ties() {
        let mut views: Vec<ManagedView> = ["d", "a", "c", "b"].iter().map(|hash| {
            let mut v = mv(10.0, 0, 30, 0, false);
            v.info_hash = (*hash).into();
            v.seeding_secs = 400_000;
            v
        }).collect();
        let members = regular_slot_members(&views, 2, 0, &mm());
        assert_eq!(members.iter().filter(|&&x| x).count(), 2);
        assert!(!members[0] && members[1] && !members[2] && members[3], "同值时稳定保留 hash a/b");
        let picked = select_slot_prune_exact(&views, &members, ZOMBIE_UPLOAD_KEEP, ZOMBIE_PROTECT_RECENT_SECS, false, 10);
        assert_eq!(picked.len(), 2);
        assert!(picked.iter().all(|&i| !members[i]));

        views.reverse();
        let reversed = regular_slot_members(&views, 2, 0, &mm());
        let kept: Vec<&str> = views.iter().zip(reversed.iter())
            .filter_map(|(v, &keep)| keep.then_some(v.info_hash.as_str())).collect();
        assert_eq!(kept, vec!["b", "a"], "输入顺序变化不改变成员集合");
    }

    #[test]
    fn partial_is_never_a_magic_slot_member_even_when_cutoff_is_zero() {
        let full = mv(10.0, 0, 30, 0, false);
        let mut partial = mv(100.0, 0, 1, 0, false);
        partial.magic_eligible = false;
        partial.official = true;
        partial.seeding_secs = 400_000;
        assert_eq!(slot_bonus_multiplier(&partial, 0.0, &mm()), OUT_OF_SLOT_BONUS_FLOOR);
        assert_eq!(regular_slot_members(&[full, partial.clone()], 50, 0, &mm()), vec![true, false]);

        partial.official = false;
        let views = vec![partial];
        let members = regular_slot_members(&views, 50, 0, &mm());
        assert_eq!(
            select_slot_prune_exact(&views, &members, ZOMBIE_UPLOAD_KEEP, ZOMBIE_PROTECT_RECENT_SECS, false, 10),
            vec![0],
            "零魔力 partial 即使普通槽未满也应可清"
        );
    }

    #[test]
    fn upload_history_credit_decays_only_when_idle_is_known() {
        let mut historical = mv(10.0, 0, 30, 0, false);
        historical.upload_per_gb = 1.0 / 3.0;
        let compatible = upload_value(&historical);
        assert!((compatible - 0.1).abs() < 1e-9, "idle=0 保持旧口径");
        historical.idle_secs = UPLOAD_HISTORY_HALF_LIFE_SECS;
        assert!(upload_value(&historical) < compatible * 0.6);
        historical.upload_per_gb = 100.0;
        historical.idle_secs = 365 * 86_400;
        assert!(upload_value(&historical) < ZOMBIE_UPLOAD_KEEP, "高历史 ratio 不能永久免清");
    }

    #[test]
    fn placement_value_uses_prediction_and_observation_on_same_scale() {
        let w = Objective::MaxUpload.weights();
        let hot = mv(20.0, 0, 5, 40, true);
        let cold = mv(20.0, 0, 30, 0, true);
        assert!(placement_value_per_gb(&hot, &w, 0.0, &mm()) > placement_value_per_gb(&cold, &w, 0.0, &mm()));

        let observed = mv(20.0, 5 * 1_048_576, 30, 0, false);
        let idle = mv(20.0, 0, 30, 0, false);
        assert!(placement_value_per_gb(&observed, &w, 0.0, &mm()) > placement_value_per_gb(&idle, &w, 0.0, &mm()));
    }

    #[test]
    fn cold_rotation_allows_only_upload_intent_officials() {
        let mut bonus_official = mv(10.0, 0, 30, 0, false);
        bonus_official.official = true;
        let mut upload_official = bonus_official.clone();
        upload_official.upload_intent = true;
        assert_eq!(
            select_cold_rotation(
                &[bonus_official, upload_official],
                FORCE_SEED_IDLE_BPS,
                ZOMBIE_UPLOAD_KEEP,
                COLD_ROTATE_PROTECT_RECENT_SECS,
                false,
                10,
            ),
            vec![1]
        );
    }

    #[test]
    fn portfolio_prefers_upload_intent_and_excludes_partial() {
        let bonus = mv(50.0, 0, 30, 0, false);
        let mut upload = mv(50.0, 0, 5, 40, false);
        upload.upload_intent = true;
        let mut partial = mv(100.0, 0, 1, 0, false);
        partial.magic_eligible = false;
        let p = crate::relative_admission::Portfolio::from_views(&[bonus.clone(), upload.clone(), partial], 0, &mm());
        assert_eq!(p.up_predicted.len(), 1);
        assert_eq!(p.base_pool_desc.len(), 2);

        upload.upload_intent = false;
        let fallback = crate::relative_admission::Portfolio::from_views(&[bonus, upload], 0, &mm());
        assert_eq!(fallback.up_predicted.len(), 2, "全无角色标签时兼容回退全体");
    }

    #[test]
    fn upload_intent_deserializes_false_for_old_payloads() {
        let v = mv(10.0, 0, 5, 1, false);
        let mut json = serde_json::to_value(&v).unwrap();
        json.as_object_mut().unwrap().remove("upload_intent");
        let restored: ManagedView = serde_json::from_value(json).unwrap();
        assert!(!restored.upload_intent);
    }

}
