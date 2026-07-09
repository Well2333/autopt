//! qBittorrent Web API v2 客户端。

use async_trait::async_trait;
use serde_json::Value;

use crate::{AddOpts, DlTorrent, Downloader, FileEntry, SpeedInfo, Source};

pub struct QbitClient {
    client: reqwest::Client,
    base: String,
    name: String,
    /// hash → 种子 comment 缓存。qBit v4.6.4 的 `/torrents/info` 不返回 comment(为空),
    /// 但 `/torrents/properties` 有(m-team 把 tid 写在 comment)。comment 静态不变,故按 hash 缓存,
    /// list() 时对 comment 为空的托管种懒补取一次(重启后 lazy 重建),避免每轮重复 per-torrent 请求。
    comment_cache: tokio::sync::Mutex<std::collections::HashMap<String, String>>,
}

impl QbitClient {
    /// 连接并登录，返回已持有 SID cookie 的客户端。
    pub async fn connect(
        name: &str,
        base: &str,
        username: &str,
        password: &str,
        proxy: Option<&str>,
    ) -> anyhow::Result<Self> {
        let base = base.trim_end_matches('/').to_string();
        let mut builder = reqwest::Client::builder()
            .cookie_store(true)
            .danger_accept_invalid_certs(false)
            .user_agent("autopt/0.1")
            .timeout(std::time::Duration::from_secs(30));
        if let Some(p) = proxy.filter(|s| !s.is_empty()) {
            match reqwest::Proxy::all(p) {
                Ok(px) => builder = builder.proxy(px),
                Err(e) => tracing::warn!("qBittorrent 代理无效 {p}: {e}"),
            }
        }
        let client = builder.build()?;
        let me = QbitClient {
            client,
            base,
            name: name.to_string(),
            comment_cache: tokio::sync::Mutex::new(std::collections::HashMap::new()),
        };
        me.login(username, password).await?;
        Ok(me)
    }

    async fn login(&self, username: &str, password: &str) -> anyhow::Result<()> {
        let url = format!("{}/api/v2/auth/login", self.base);
        let resp = self
            .client
            .post(&url)
            .header("Referer", &self.base)
            .form(&[("username", username), ("password", password)])
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !login_ok(status.is_success(), &body) {
            anyhow::bail!("qBittorrent 登录失败 (status={status}, body={body})");
        }
        Ok(())
    }

    fn url(&self, path: &str) -> String {
        format!("{}/api/v2{}", self.base, path)
    }

    /// 取单个种子的 comment（`/torrents/properties`）。失败/无则 None。
    async fn properties_comment(&self, hash: &str) -> Option<String> {
        let url = self.url("/torrents/properties");
        let v: Value = self
            .client
            .get(&url)
            .query(&[("hash", hash)])
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?
            .json()
            .await
            .ok()?;
        v.get("comment")
            .and_then(|c| c.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    }

    /// 为 comment 为空的**托管种**(标签含 `autopt`)从 `/torrents/properties` 懒补 comment(含 m-team tid),
    /// 按 hash 缓存(comment 静态,只取一次)。避免每轮对全部种做 per-torrent 请求;每次至多补 `MAX` 个,
    /// 大量种时分几轮预热(tid 非即时必需)。qBit v4.6.4 的 /torrents/info 不返回 comment 才需要此补取。
    async fn enrich_comments(&self, list: &mut [DlTorrent]) {
        const MAX_FETCH_PER_CALL: usize = 80;
        // 先用缓存回填,并挑出仍缺 comment 的托管种。
        let mut to_fetch: Vec<String> = Vec::new();
        {
            let cache = self.comment_cache.lock().await;
            for t in list.iter_mut() {
                if !t.comment.trim().is_empty() {
                    continue;
                }
                if let Some(c) = cache.get(&t.hash) {
                    t.comment = c.clone();
                } else if t.tags.iter().any(|x| x == "autopt") {
                    to_fetch.push(t.hash.clone());
                }
            }
        }
        if to_fetch.is_empty() {
            return;
        }
        for hash in to_fetch.into_iter().take(MAX_FETCH_PER_CALL) {
            if let Some(c) = self.properties_comment(&hash).await {
                self.comment_cache.lock().await.insert(hash.clone(), c.clone());
                if let Some(t) = list.iter_mut().find(|t| t.hash == hash) {
                    t.comment = c;
                }
            }
        }
    }
}

/// 判定 qBittorrent 登录是否成功（纯逻辑）。
/// 旧版：200 + "Ok."；新版：204 No Content（空体）；凭据错误：200 + "Fails."。
fn login_ok(status_success: bool, body: &str) -> bool {
    status_success && !body.trim().eq_ignore_ascii_case("Fails.")
}

#[cfg(test)]
mod login_tests {
    use super::login_ok;

    #[test]
    fn accepts_ok_and_204_empty() {
        assert!(login_ok(true, "Ok.")); // 旧版 200 Ok.
        assert!(login_ok(true, "")); // 新版 204 空体
        assert!(login_ok(true, "  ")); // 空白体
    }

    #[test]
    fn rejects_fails_and_non_2xx() {
        assert!(!login_ok(true, "Fails.")); // 凭据错误
        assert!(!login_ok(true, "fails.")); // 大小写不敏感
        assert!(!login_ok(false, "")); // 403 被封等
    }
}

/// 把 `/torrents/info` 的一条 JSON 映射为 DlTorrent。
pub fn map_torrent(t: &Value) -> DlTorrent {
    let tags = t
        .get("tags")
        .and_then(|v| v.as_str())
        .map(|s| {
            s.split(',')
                .map(|x| x.trim().to_string())
                .filter(|x| !x.is_empty())
                .collect()
        })
        .unwrap_or_default();
    DlTorrent {
        hash: t.get("hash").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        name: t.get("name").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        size: t.get("size").and_then(|v| v.as_u64()).unwrap_or(0),
        save_path: t
            .get("save_path")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        state: t.get("state").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        uploaded: t.get("uploaded").and_then(|v| v.as_u64()).unwrap_or(0),
        ratio: t.get("ratio").and_then(|v| v.as_f64()).unwrap_or(0.0),
        upspeed: t.get("upspeed").and_then(|v| v.as_u64()).unwrap_or(0),
        seeding_time: t.get("seeding_time").and_then(|v| v.as_i64()).unwrap_or(0),
        tags,
        category: t.get("category").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        progress: t.get("progress").and_then(|v| v.as_f64()).unwrap_or(0.0),
        tracker: t.get("tracker").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        // 种子 comment（m-team 把站点 tid 写在此；qBit /torrents/info 列表原样返回，用于派生 torrent_id）。
        comment: t.get("comment").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        // 集群人数（tracker 汇报）：qBit `num_complete`/`num_incomplete`，缺失为 0。
        seeders: t.get("num_complete").and_then(|v| v.as_u64()).unwrap_or(0),
        leechers: t.get("num_incomplete").and_then(|v| v.as_u64()).unwrap_or(0),
        // 死种检测所需（/torrents/info 已原样返回，零额外请求）。
        added_on: t.get("added_on").and_then(|v| v.as_i64()).unwrap_or(0),
        dlspeed: t.get("dlspeed").and_then(|v| v.as_u64()).unwrap_or(0),
        time_active: t.get("time_active").and_then(|v| v.as_i64()).unwrap_or(0),
        downloaded: t.get("downloaded").and_then(|v| v.as_u64()).unwrap_or(0),
        // 完整度 availability（缺失/无读数 → -1.0，使死种规则C 不据此误判）。
        availability: t.get("availability").and_then(|v| v.as_f64()).unwrap_or(-1.0),
        // 最后见到完整副本时刻 seen_complete（缺失 → 0=从未见过）。
        seen_complete: t.get("seen_complete").and_then(|v| v.as_i64()).unwrap_or(0),
    }
}

#[async_trait]
impl Downloader for QbitClient {
    fn id(&self) -> &str {
        &self.name
    }

    async fn list(&self) -> anyhow::Result<Vec<DlTorrent>> {
        let url = self.url("/torrents/info");
        let arr: Vec<Value> = self
            .client
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let mut list: Vec<DlTorrent> = arr.iter().map(map_torrent).collect();
        self.enrich_comments(&mut list).await;
        Ok(list)
    }

    async fn list_downloading(&self) -> anyhow::Result<Vec<DlTorrent>> {
        // qBit 支持 filter=downloading，只返回下载中的种子（轻量，T1 用）。
        let url = self.url("/torrents/info?filter=downloading");
        let arr: Vec<Value> = self
            .client
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(arr.iter().map(map_torrent).collect())
    }

    async fn add(&self, src: Source, opts: &AddOpts) -> anyhow::Result<Option<String>> {
        let url = self.url("/torrents/add");
        let mut form = reqwest::multipart::Form::new();
        match src {
            Source::Url(u) => form = form.text("urls", u),
            Source::Bytes(b) => {
                let part = reqwest::multipart::Part::bytes(b)
                    .file_name("a.torrent")
                    .mime_str("application/x-bittorrent")?;
                form = form.part("torrents", part);
            }
        }
        if let Some(sp) = &opts.save_path {
            form = form.text("savepath", sp.clone());
        }
        if let Some(c) = &opts.category {
            form = form.text("category", c.clone());
        }
        if !opts.tags.is_empty() {
            form = form.text("tags", opts.tags.join(","));
        }
        form = form.text("paused", if opts.paused { "true" } else { "false" });
        let resp = self
            .client
            .post(&url)
            .header("Referer", &self.base)
            .multipart(form)
            .send()
            .await?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            anyhow::bail!("qBittorrent 加种失败 (status={status}, body={body})");
        }
        // qBit v4 对「重复种子/无效种子」返回 200 + "Fails."——不校验 body 会把失败当成功
        //（假『已加种』日志 + 每轮白耗一次站点下载令牌）。
        if body.trim().eq_ignore_ascii_case("fails.") {
            anyhow::bail!("qBittorrent 拒绝加种 (body=Fails.，通常=种子已存在或 .torrent 无效)");
        }
        // qBit add 不返回 hash；依赖标签去重/纳管。
        Ok(None)
    }

    async fn add_tags(&self, hashes: &[String], tags: &[String]) -> anyhow::Result<()> {
        if hashes.is_empty() || tags.is_empty() {
            return Ok(());
        }
        let url = self.url("/torrents/addTags");
        let resp = self
            .client
            .post(&url)
            .header("Referer", &self.base)
            .form(&[("hashes", hashes.join("|")), ("tags", tags.join(","))])
            .send()
            .await?;
        resp.error_for_status()?;
        Ok(())
    }

    async fn remove_tags(&self, hashes: &[String], tags: &[String]) -> anyhow::Result<()> {
        if hashes.is_empty() || tags.is_empty() {
            return Ok(());
        }
        let url = self.url("/torrents/removeTags");
        let resp = self
            .client
            .post(&url)
            .header("Referer", &self.base)
            .form(&[("hashes", hashes.join("|")), ("tags", tags.join(","))])
            .send()
            .await?;
        resp.error_for_status()?;
        Ok(())
    }

    async fn list_tags(&self) -> anyhow::Result<Vec<String>> {
        let url = self.url("/torrents/tags");
        let arr: Vec<String> = self
            .client
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(arr)
    }

    async fn is_unregistered(&self, hash: &str) -> anyhow::Result<bool> {
        // /torrents/trackers 返回该种的 tracker 列表；被站点移除时真实 tracker 的 msg 含 "unregistered"/"not registered"。
        // 排除 **[DHT]/[PeX]/[LSD]** 伪条目；保守：仅在明确 unregistered/not registered/not found 时判为已移除，
        // 避免把"暂时联系不上"误删。
        let url = self.url("/torrents/trackers");
        let resp = self
            .client
            .get(&url)
            .header("Referer", &self.base)
            .query(&[("hash", hash)])
            .send()
            .await?;
        if !resp.status().is_success() {
            return Ok(false);
        }
        let arr: Vec<serde_json::Value> = resp.json().await.unwrap_or_default();
        let unreg = arr.iter().any(|t| {
            let turl = t.get("url").and_then(|v| v.as_str()).unwrap_or("");
            if turl.starts_with("**") {
                return false; // DHT/PeX/LSD 伪 tracker
            }
            let msg = t.get("msg").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
            msg.contains("unregistered")
                || msg.contains("not registered")
                || msg.contains("torrent not found")
                || msg.contains("not exist")
        });
        Ok(unreg)
    }

    async fn delete_tags(&self, tags: &[String]) -> anyhow::Result<()> {
        if tags.is_empty() {
            return Ok(());
        }
        let url = self.url("/torrents/deleteTags");
        let resp = self
            .client
            .post(&url)
            .header("Referer", &self.base)
            .form(&[("tags", tags.join(","))])
            .send()
            .await?;
        resp.error_for_status()?;
        Ok(())
    }

    async fn set_force_start(&self, hashes: &[String], value: bool) -> anyhow::Result<()> {
        if hashes.is_empty() {
            return Ok(());
        }
        let url = self.url("/torrents/setForceStart");
        self.client
            .post(&url)
            .header("Referer", &self.base)
            .form(&[("hashes", hashes.join("|")), ("value", value.to_string())])
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    async fn set_upload_limit(&self, hash: &str, bytes_per_sec: i64) -> anyhow::Result<()> {
        let limit = bytes_per_sec.max(0); // 0=不限速
        let url = self.url("/torrents/setUploadLimit");
        self.client
            .post(&url)
            .header("Referer", &self.base)
            .form(&[("hashes", hash.to_string()), ("limit", limit.to_string())])
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    async fn set_share_limits(&self, hashes: &[String], ratio: f64, seeding_secs: i64, inactive_secs: i64) -> anyhow::Result<()> {
        if hashes.is_empty() {
            return Ok(());
        }
        // qBit 时长用「分钟」；负值是哨兵(-1 无限 / -2 全局)，原样传、不换算。
        let to_min = |v: i64| if v < 0 { v } else { v / 60 };
        let url = self.url("/torrents/setShareLimits");
        self.client
            .post(&url)
            .header("Referer", &self.base)
            .form(&[
                ("hashes", hashes.join("|")),
                ("ratioLimit", format!("{ratio}")),
                ("seedingTimeLimit", to_min(seeding_secs).to_string()),
                ("inactiveSeedingTimeLimit", to_min(inactive_secs).to_string()),
            ])
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    async fn delete(&self, hash: &str, delete_files: bool) -> anyhow::Result<()> {
        let url = self.url("/torrents/delete");
        let resp = self
            .client
            .post(&url)
            .header("Referer", &self.base)
            .form(&[
                ("hashes", hash.to_string()),
                ("deleteFiles", delete_files.to_string()),
            ])
            .send()
            .await?;
        resp.error_for_status()?;
        Ok(())
    }

    async fn free_space(&self, _path: Option<&str>) -> anyhow::Result<Option<u64>> {
        let url = self.url("/sync/maindata");
        let v: Value = self
            .client
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let free = v
            .pointer("/server_state/free_space_on_disk")
            .and_then(|x| x.as_u64());
        Ok(free)
    }

    async fn set_download_limit(&self, hash: &str, bytes_per_sec: i64) -> anyhow::Result<()> {
        // qBit：limit 单位 B/s，0=不限速（解除限速）。停下载传 1（≈0），种子仍继续上传。
        // bytes_per_sec<=0 → 解除限速(0)；>0 → 该速率。
        let limit = if bytes_per_sec <= 0 { 0 } else { bytes_per_sec };
        let url = self.url("/torrents/setDownloadLimit");
        let resp = self
            .client
            .post(&url)
            .header("Referer", &self.base)
            .form(&[("hashes", hash.to_string()), ("limit", limit.to_string())])
            .send()
            .await?;
        resp.error_for_status()?;
        Ok(())
    }

    async fn files(&self, hash: &str) -> anyhow::Result<Vec<FileEntry>> {
        let url = self.url("/torrents/files");
        let arr: Vec<Value> = self
            .client
            .get(&url)
            .query(&[("hash", hash)])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(arr
            .iter()
            .enumerate()
            .map(|(i, f)| FileEntry {
                // qBit 文件 id = 数组下标(index 字段也有,优先用它,回退下标)。
                index: f.get("index").and_then(|v| v.as_u64()).unwrap_or(i as u64) as u32,
                name: f.get("name").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
                size: f.get("size").and_then(|v| v.as_u64()).unwrap_or(0),
                progress: f.get("progress").and_then(|v| v.as_f64()).unwrap_or(0.0),
                priority: f.get("priority").and_then(|v| v.as_u64()).unwrap_or(1) as u32,
                availability: f.get("availability").and_then(|v| v.as_f64()).unwrap_or(-1.0),
            })
            .collect())
    }

    async fn set_file_priorities(&self, hash: &str, indices: &[u32], priority: u32) -> anyhow::Result<()> {
        if indices.is_empty() {
            return Ok(());
        }
        // POST /torrents/filePrio: id=下标用 | 连接, priority 单值(0/1/6/7)。种在 checking/moving 等态可能 409,忽略交下轮重试。
        let ids = indices.iter().map(|i| i.to_string()).collect::<Vec<_>>().join("|");
        let url = self.url("/torrents/filePrio");
        let _ = self
            .client
            .post(&url)
            .header("Referer", &self.base)
            .form(&[("hash", hash.to_string()), ("id", ids), ("priority", priority.to_string())])
            .send()
            .await?;
        Ok(())
    }

    async fn speed_info(&self) -> anyhow::Result<Option<SpeedInfo>> {
        // /transfer/info 同时给出当前全局速率与生效的全局限速（含 alt 模式），单位 B/s。
        let url = self.url("/transfer/info");
        let v: Value = self
            .client
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(Some(parse_transfer_info(&v)))
    }

    async fn active_torrent_limit(&self) -> anyhow::Result<Option<usize>> {
        let url = self.url("/app/preferences");
        let v: Value = self
            .client
            .get(&url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(parse_active_torrent_limit(&v))
    }
}

/// 解析 qBit `/app/preferences` 的**有效活动种子数上限**：`queueing_enabled=false` → None(不限)；
/// 开启则取 `max_active_torrents` 与 `max_active_uploads` 的更紧者（做种活动同时受二者约束；-1/0=该项不限）。
pub fn parse_active_torrent_limit(v: &Value) -> Option<usize> {
    let queueing = v.get("queueing_enabled").and_then(|x| x.as_bool()).unwrap_or(false);
    if !queueing {
        return None;
    }
    let pos = |key: &str| v.get(key).and_then(|x| x.as_i64()).filter(|&n| n > 0).map(|n| n as usize);
    match (pos("max_active_torrents"), pos("max_active_uploads")) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

/// 解析 qBit `/transfer/info`：限速为 0 视为「未限速」(None)。
pub fn parse_transfer_info(v: &Value) -> SpeedInfo {
    let nz = |key: &str| v.get(key).and_then(|x| x.as_u64()).filter(|&n| n > 0);
    SpeedInfo {
        up_speed: v.get("up_info_speed").and_then(|x| x.as_u64()).unwrap_or(0),
        dl_speed: v.get("dl_info_speed").and_then(|x| x.as_u64()).unwrap_or(0),
        up_limit: nz("up_rate_limit"),
        dl_limit: nz("dl_rate_limit"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_active_limit_derives_tighter_of_two() {
        assert_eq!(parse_active_torrent_limit(&json!({"queueing_enabled": false})), None);
        assert_eq!(parse_active_torrent_limit(&json!({"queueing_enabled": true, "max_active_torrents": 90, "max_active_uploads": 80})), Some(80));
        assert_eq!(parse_active_torrent_limit(&json!({"queueing_enabled": true, "max_active_torrents": 90, "max_active_uploads": -1})), Some(90));
        assert_eq!(parse_active_torrent_limit(&json!({"queueing_enabled": true, "max_active_torrents": -1, "max_active_uploads": -1})), None);
        assert_eq!(parse_active_torrent_limit(&json!({"queueing_enabled": true, "max_active_uploads": 250})), Some(250));
    }

    #[test]
    fn map_torrent_parses_tags_and_fields() {
        let t = json!({
            "hash": "abc123",
            "name": "X",
            "size": 1000u64,
            "save_path": "/downloads",
            "state": "uploading",
            "uploaded": 500u64,
            "ratio": 1.5,
            "upspeed": 2048u64,
            "seeding_time": 3600,
            "tags": "autopt, autopt:mteam",
            "category": "movies",
            "progress": 1.0,
            "comment": "1202558"
        });
        let d = map_torrent(&t);
        assert_eq!(d.hash, "abc123");
        assert_eq!(d.size, 1000);
        assert_eq!(d.tags, vec!["autopt", "autopt:mteam"]);
        assert_eq!(d.seeding_time, 3600);
        assert!((d.ratio - 1.5).abs() < 1e-9);
        // comment 携带站点 tid（列表接口原样返回）。
        assert_eq!(d.comment, "1202558");
    }

    #[test]
    fn map_torrent_empty_tags() {
        let d = map_torrent(&json!({"hash":"h","tags":""}));
        assert!(d.tags.is_empty());
        assert_eq!(d.comment, ""); // 缺 comment → 空
    }

    #[test]
    fn transfer_info_maps_speeds_and_limits() {
        let s = parse_transfer_info(&json!({
            "up_info_speed": 1048576u64, "dl_info_speed": 2097152u64,
            "up_rate_limit": 5242880u64, "dl_rate_limit": 0u64
        }));
        assert_eq!(s.up_speed, 1048576);
        assert_eq!(s.dl_speed, 2097152);
        assert_eq!(s.up_limit, Some(5242880));
        assert_eq!(s.dl_limit, None); // 0 → 未限速
    }
}
