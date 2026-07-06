# WIP：魔力模型校准成真实 m-team + 官方种有条件保护

分支 `feat/platform-hardening`。3 个 subagent 交叉推导(背包/稳态/实现)后实施。

## 校准(去除误算,贴合真实公式)
- `estimate_bonus_rate = 体积(线性) × rarity × 官方乘子(1+p)`;`official_multiplier=1+OFFICIAL_PREMIUM(0.25)`。
  删 `OFFICIAL_K`、`bonus_parts`(S^1.5 超线性)、`official_bonus_contribution`。
- `candidate_score` 删 `base_saturated` 参数 + `SATURATED_BASE_FACTOR`(伪50饱和);`BONUS_NORM` 120→50。
  真实"普通仅前50计魔力"由 `relative_admission::admit_bonus`(官方 bypass)承担,不再用全局折扣近似。

## 官方种「有条件保护」——价值靠经济学,不靠误算
用户洞见:官方不占 50 普通槽、永久产魔力 → 更值得保护;但要靠正确经济学而非 S^1.5 虚高。
- 新增 `should_sacrifice_official` / `reclaim_eligible_guarded` / `steady_regular_vpg`。
- **删官方保普通的苛刻条件**(两路推导收敛):
  1. 硬:`regular_count < 50`(满槽时边际普通魔力≈0,删官方保普通永不最优);
  2. 软:普通候选**稳态**每GB魔力 > 官方每GB(rarity_O·(1+p)) × `OFFICIAL_SACRIFICE_MARGIN(1.5)`。
  稳态 = 稀缺红利按 `STEADY_REGULAR_DECAY(0.5)` 打折(普通的高 rarity 是暂时红利,随做种人数增长蒸发;
  官方 (1+p) 永久)。净效果:官方近乎永远胜出,极苛刻——正是用户要的。
- 接入被动以旧换新 `plan_placement`(victim 过滤,仅当触发候选是普通种时保护官方);
  `EvictGuard` 经 try_passive/burst_evict 传入;`regular_count` 由 dl_views 非官方 + nonmanaged 算。
- 主动回收 `select_reclaim` 暂未加(两下载器均 passive,不走该路);待用。

## 验证
- `cargo test --workspace` 全绿(177;新增 official_sacrifice_is_strict / reclaim_guard_protects_official /
  official_boosts_but_is_linear_per_gb 等)。
- release 重建热重启:2 下载器连接、托管 324、**0 删除**;校准后候选评分落在合理区间(0.68–4.80,无 S^1.5 爆量);
  新增 1 个魔力种到 qbit-r18(bonus_only)。R18 的 235 种仍受 protected 保护。

## 注意/后续
- 参数 `OFFICIAL_PREMIUM/OFFICIAL_SACRIFICE_MARGIN/STEADY_REGULAR_DECAY/BONUS_NORM` 目前为常量,
  日后可外置到 RecommendTuning。
- 时间因子 `tf=1−10^(−种龄/4周)` 未实装(需给 ManagedView/SiteInfo 加种龄;老种≈1,低优先)。
- 校准使官方在**选种**侧不再被 S^1.5 超额偏好(更准);其"受保护"改由回收闸 + 不占50槽体现。

## 追加(同分支):select_reclaim 官方保护 + 种龄时间因子 + R18 dry-run
- `select_reclaim`(主动回收)改**两段式**:先只删普通(非官方)种,官方种仅当删尽合格普通仍腾不够才作
  最后手段并入。官方在主动回收中也获保护。新增单测 `select_reclaim_deletes_regular_before_official`。
- **种龄时间因子**:`estimate_bonus_rate ×= time_factor(age_secs)`,`tf=1−10^(−种龄周/4)`(老种≈1、
  age 未知→1.0 不惩罚)。`ManagedView` 加 `age_secs`、`SiteInfo` 加 `created_at`,scan put_site 带
  createdDate,三处 get_site 覆盖回填 age;候选侧从 TorrentView.age_secs 取。新增单测 `time_factor_penalizes_new_not_old`。
- **R18 dry-run(校准模型,忽略 protected)**:235 种(官方117/普通118),value_per_gb 2.14–4.55。
  - 若无保护、且有空间压力:**最先被回收的全是高做种数的普通种**(FC2-PPV 592做种、OF内容、热门JAV),
    它们 rarity→1、非官方,价值最低——经济学正确。
  - **最该保留的是低做种官方种**(ATOM 系列 3–5 做种,rarity 高 × 1.25)。
  - 官方闸:账号普通在管 >> 50 → 硬条件 false → **面对普通候选时官方种被强保护、永不回收(无需 protected 标签)**。
  - 结论:**官方 R18 种即便不单独 protect 也安全**(靠闸);**普通 R18 种不受闸保护**,靠 protected 标签兜底;
    且当前 R18 在 4TB/6TB(未满)→ 现在根本不触发回收。
