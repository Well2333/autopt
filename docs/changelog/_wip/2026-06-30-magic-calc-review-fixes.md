# WIP：魔力计算多方审阅 + 明确 bug 修复

分支 `feat/platform-hardening` 草稿。3 个 subagent 并行审阅魔力计算(scoring.rs 正确性 / 数据流 / 对照 NexusPHP 真实公式)。

## 真实公式(NexusPHP 源码确证)
`A=Σ(1−10^(−age/4wk))·size·rarity(N)`；`B=B0·(2/π)·arctan(A/300)`。体积**线性**、时间是**种子年龄**(非做种时长,老种≈1)、rarity 本项目**正确**、官方是**有界%乘子(非S^1.5)**、"50上限"实为全局 arctan(无按数量阈值)。详见 memory `mteam-magic-formula`。

## 已修复(明确 bug,本次)
- `scoring::rarity` 改 `seeders.max(1)`:修 `rarity(0)=3.08>独种2.414` 反常(未知做种数被误判为超稀缺而虚高魔力)。+单测。
- `scan_account` 构建 dl_views 后补 `get_site` 覆盖 seeders/leechers/official:原来仅 reclaim/monitor 补,scan 被动以旧换新用"半残"数据(官方仅靠种名、做种数兜底)→ 易误删官方种。现三路口径一致。

## 已识别但**未改**(精度 vs 保护 权衡,待用户定)
- **官方 S^1.5 → 有界%乘子**:真实官方是 ~+25% 线性乘子。当前 S^1.5 极度高估大官方种——但这恰好**保护**官方种不被回收,符合用户"勿误删高魔力种"。改成真实模型会让官方种更易被删。**故不擅自改**。
- **去掉伪 50-count 饱和(SATURATED_BASE_FACTOR)**:真实是全局 arctan(排序中约掉)。改动影响"满槽时偏好官方"的行为。
- **时间/年龄因子**:补 `(1−10^(−age/4wk))` 需给 ManagedView/SiteInfo 加种子发布时间;主要压低**新种**(老种≈1,不解决用户关心的老种)。低优先。
- **value() 魔力归一**:回收侧未除 BONUS_NORM,致回收近乎只看 rarity;但 bonus 主导也保护了高魔力 idle 种不被删——改归一是双刃。

## 验证
cargo test --workspace 全绿(176);release 重建热重启,2 下载器连接、托管 332、0 删除。

## 用户假设的纠正
"老种因做种人数高被低估"——经源码核对**不成立**:高做种数→rarity 趋下限 1(是地板不是惩罚),老种年龄因子≈1。老种未被时间/稀缺低估;真正的量级失真来自官方 S^1.5(是高估、非低估)。
