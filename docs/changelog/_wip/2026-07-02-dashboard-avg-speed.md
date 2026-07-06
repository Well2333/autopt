---
date: 2026-07-02
branch: feat/platform-hardening
type: feature
scope: cache, config, http, web
guideline_changed: false
---

# 主页下载器卡片显示「近一段时间下/上行均速」(三档:默认 T1/5分钟/1小时,可配,每档下限 T1)

## 做了什么
- `cache.rs`:`DlCache` 复用现有 EMA 机制,新增**展示专用**多档平滑均速 `up_ema_disp`/`dl_ema_disp`(Vec,与各窗口一一对应,
  与上行饱和用的 `up_ema` 分开互不影响);`observe_display(up, dl, &windows, dt)` 按各档独立 α 更新,档数变化自动重播种;T1 轮询顺带更新(零额外请求)。
- `config/mod.rs`:`RefreshConfig` 加 `dashboard_speed_windows_secs: Vec<u64>`(**默认 [T1(10)、300(5分钟)、3600(1小时)]**);
  `clamped()` 每档夹到 **[t1_secs, 3600]**(不能低于采样间隔),空则回退默认三档。
- `http.rs`:dashboard API 每个下载器输出 `avg_dl`/`avg_up` 数组(字节/秒),顶层输出 `speed_windows_secs` 数组供 WebUI 标签。
- WebUI:`StorageGauge` 卡片底部渲染三行「近 <档> 均速 ↓下行 ↑上行」(fmtRate,标签按秒/分钟/小时智能显示);
  `Global.svelte` 数据刷新分类加三个「主页均速·档1/2/3 秒」输入(下限 = T1);types.ts 同步数组类型。

## 为什么
- 用户:主页下载器卡片标注该下载器近一段时间的下/上行均速。初版单档(默认5分钟);后按用户要求**改为三档**(默认 T1/5分钟/1小时),
  短档灵敏反映当前、长档反映趋势。每档下限 = T1(原「3×T1」随三档化调整为「不低于采样间隔 T1」)。

## 影响的文件 / 范围
- `crates/app/src/cache.rs`、`crates/app/src/config/mod.rs`、`crates/app/src/http.rs`
- `web/src/components/StorageGauge.svelte`、`web/src/pages/Dashboard.svelte`、`web/src/pages/Global.svelte`、`web/src/lib/types.ts`

## 注意事项 / 已测
- 已测:后端全量测试通过;release(嵌入新前端)构建通过;真机部署 health 200;
  dashboard API 返回 `speed_windows_secs=[10,300,3600]` 与各下载器三档 avg_dl/avg_up 数组(well404 ↓53.2/46.0/45.4 MB/s 等);
  **浏览器实测**两张卡片各渲染三行「近 10s / 近 5 分钟 / 近 1 小时 均速 ↓↑」。
- EMA 以 T1(默认10s)采样、各档按自身窗口平滑,启动后约一个窗口收敛;窗口下限由后端 clamped() 权威强制 = T1。
