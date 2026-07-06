# WIP：下载器「种子偏好」分类(均衡/偏好上行/仅上行/偏好魔力/仅魔力)

分支 `feat/platform-hardening` 草稿。

## 需求
给每个下载器加种子偏好:常规均衡;高带宽机器可设偏好上行/仅上行;大容量低带宽机器可设
偏好魔力/仅魔力。「仅 X」类**硬性拒收另一类型**的新种。

## 做了什么
- `crates/app/src/config/mod.rs`：新增枚举 `DownloaderPreference`
  {Balanced(默认)/PreferUpload/UploadOnly/PreferBonus/BonusOnly}，方法 `allows_upload()/allows_bonus()`
  (硬过滤)、`weight_bias(is_upload)`(软路由系数:偏好该类×2、允许非偏好×0.5、其余×1)；
  `DownloaderConfig` 加 `preference` 字段(serde default=Balanced，旧配置无此字段也能加载)。
- `crates/app/src/orchestrator/mod.rs` 选种放置：
  - 配额修正：若没有任何启用下载器接受某类(仅上行/仅魔力场景)，该类配额清零并入另一类，避免浪费；
  - 下载器绑定：按候选 kind 硬过滤(`allows_upload/bonus`)、`weight × weight_bias` 软路由；
  - 无可用下载器时区分日志原因（「种子偏好限制」vs「上行饱和」）。
  - 仅影响**添加新种**；不改已做种回收。
- WebUI：`types.ts` 加 `DownloaderPreference` 类型 + 字段；`DownloaderEditor.svelte` 加「种子偏好」
  下拉(5 选项 + 随选项变化的说明)；`SetupWizard.svelte`/编辑器 `blank()` 字面量补默认 'balanced'。

## 验证
- `cargo test --workspace` 全绿(174;新增 `downloader_preference_accepts_and_bias`)。
- `svelte-check` 0 错；`vite build` 通过；release 重建并热重启上线，`/api/config` 回读
  `downloader.preference=balanced`。
- 浏览器实测(bun+playwright+chrome):下载器编辑器「种子偏好」下拉渲染正常、5 选项齐全、
  选「仅魔力」说明随之更新。

## 注意 / 后续
- 软路由权重(×2 / ×0.5)仅多下载器时影响“路由到谁”，单下载器无效果；硬过滤(仅 X)单/多机均生效。
- 候选 kind 在准入阶段固定(up_ok 优先判 Upload)；双匹配种被判 Upload，故「仅魔力」下载器不会收到
  双匹配种——当前单下载器场景无影响，多下载器若需要可后续让双匹配按目标下载器偏好动态归类。
