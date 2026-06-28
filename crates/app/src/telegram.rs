//! Telegram 受限入站：配对(2FA 取 chat_id) + 单一 `/tunnel` 指令（cloudflared 临时链接）。
//!
//! 全 bot 只有一个 getUpdates 消费者（listener），同时处理配对验证码与指令。

use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tokio::process::Command as TokioCommand;

use crate::state::AppState;

pub const PAIR_TTL_SECS: i64 = 300;
pub const TUNNEL_TTL_SECS: u64 = 600;

/// 一次配对会话（内存态，短时）。
#[derive(Clone, Serialize)]
pub struct PairSession {
    pub code: String,
    pub status: String, // waiting | paired | expired
    pub chat_id: Option<String>,
    pub expires_at: i64,
}

/// 正在运行的 listener 句柄（按 token 区分，token 变才重启）。
pub struct TgListenerHandle {
    pub token: String,
    pub handle: tokio::task::JoinHandle<()>,
}

/// 当前临时隧道。
pub struct TunnelHandle {
    pub url: String,
    pub expires_at: i64,
    pub kill: tokio::task::JoinHandle<()>,
}

// ---------------- 纯逻辑（可测） ----------------

/// 从一行文本里提取 trycloudflare 链接。
pub fn extract_tunnel_url(s: &str) -> Option<String> {
    let i = s.find("https://")?;
    let rest = &s[i..];
    let end = rest
        .find(|c: char| c.is_whitespace())
        .unwrap_or(rest.len());
    let url = rest[..end].trim_end_matches(|c: char| matches!(c, '.' | ',' | '|' | ')' | '"'));
    if url.contains("trycloudflare.com") {
        Some(url.to_string())
    } else {
        None
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Cmd {
    Tunnel,
    Help,
    None,
}

/// 解析指令（去掉 @botname 后缀）。
pub fn parse_command(text: &str) -> Cmd {
    let first = text.trim().split_whitespace().next().unwrap_or("");
    let cmd = first.split('@').next().unwrap_or("");
    match cmd {
        "/tunnel" | "/link" => Cmd::Tunnel,
        "/start" | "/help" => Cmd::Help,
        _ => Cmd::None,
    }
}

/// 是否像一个 6 位配对验证码。
pub fn is_pair_code(text: &str) -> bool {
    let t = text.trim();
    t.len() == 6 && t.chars().all(|c| c.is_ascii_digit())
}

// ---------------- listener 生命周期 ----------------

/// Telegram 连接参数（token + 自定义 API 基址 + 代理）。
#[derive(Clone, PartialEq, Eq)]
pub struct TgConn {
    pub token: String,
    pub api_base: String,
    pub proxy: Option<String>,
}

impl TgConn {
    fn key(&self) -> String {
        format!("{}|{}|{}", self.token, self.api_base, self.proxy.clone().unwrap_or_default())
    }
}

/// 取当前启用的 Telegram 渠道连接参数（token 解密 + api_base + 代理）。
pub async fn current_telegram_conn(state: &AppState) -> Option<TgConn> {
    let cfg = state.config.read().await;
    let proxy = cfg.global.network.proxy_for("telegram").map(|s| s.to_string());
    for ch in &cfg.global.notifications.channels {
        if ch.enabled && ch.kind == "telegram" {
            let token = ch
                .settings
                .get("token_enc")
                .and_then(|v| v.as_str())
                .map(|e| state.crypto.open(e).unwrap_or_default())
                .unwrap_or_default();
            if token.is_empty() {
                continue;
            }
            let api_base = ch
                .settings
                .get("api_base")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("https://api.telegram.org")
                .trim_end_matches('/')
                .to_string();
            return Some(TgConn { token, api_base, proxy });
        }
    }
    None
}

fn tg_client(proxy: Option<&str>) -> reqwest::Client {
    let mut b = reqwest::Client::builder().timeout(Duration::from_secs(35));
    if let Some(p) = proxy.filter(|s| !s.is_empty()) {
        if let Ok(px) = reqwest::Proxy::all(p) {
            b = b.proxy(px);
        }
    }
    b.build().unwrap_or_default()
}

/// 确保 listener 与当前配置一致（token/基址/代理变化才重启；无 token 则停止）。
pub async fn ensure_listener(state: &AppState) {
    let conn = current_telegram_conn(state).await;
    let key = conn.as_ref().map(|c| c.key());
    let mut guard = state.tg_listener.lock().await;
    if let Some(h) = guard.as_ref() {
        if Some(&h.token) == key.as_ref() && !h.handle.is_finished() {
            return;
        }
        h.handle.abort();
        *guard = None;
    }
    if let (Some(conn), Some(key)) = (conn, key) {
        let st = state.clone();
        let handle = tokio::spawn(async move { run_listener(st, conn).await });
        *guard = Some(TgListenerHandle { token: key, handle });
        state.log("info", "Telegram 入站监听已启动");
    }
}

async fn run_listener(state: AppState, conn: TgConn) {
    let client = tg_client(conn.proxy.as_deref());
    let token = conn.token.clone();
    let url = format!("{}/bot{token}/getUpdates", conn.api_base);
    let mut offset: i64 = -1;
    let mut drained = false;
    loop {
        let mut q: Vec<(&str, String)> = vec![("timeout", "20".to_string())];
        if offset >= 0 {
            q.push(("offset", offset.to_string()));
        }
        let val: Value = match client.get(&url).query(&q).send().await {
            Ok(r) => match r.json().await {
                Ok(v) => v,
                Err(_) => {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    continue;
                }
            },
            Err(_) => {
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };
        let Some(arr) = val.get("result").and_then(|v| v.as_array()) else {
            tokio::time::sleep(Duration::from_secs(3)).await;
            continue;
        };
        for up in arr {
            if let Some(uid) = up.get("update_id").and_then(|v| v.as_i64()) {
                offset = uid + 1;
            }
            // 首批仅推进 offset，跳过历史消息（避免误触发旧验证码/指令）
            if !drained {
                continue;
            }
            let msg = up.get("message").or_else(|| up.get("edited_message"));
            if let Some(msg) = msg {
                let chat_id = msg.pointer("/chat/id").and_then(|v| v.as_i64());
                let text = msg.get("text").and_then(|v| v.as_str()).unwrap_or("");
                if let Some(cid) = chat_id {
                    dispatch(&state, &conn, cid, text).await;
                }
            }
        }
        drained = true;
    }
}

async fn dispatch(state: &AppState, conn: &TgConn, chat_id: i64, text: &str) {
    let cid = chat_id.to_string();

    // 1) 配对验证码
    if is_pair_code(text) {
        let matched = {
            let mut p = state.pairing.write().await;
            let now = crate::util::now_secs();
            let mut hit = false;
            for s in p.values_mut() {
                if s.status == "waiting" && s.expires_at > now && s.code == text.trim() {
                    s.status = "paired".into();
                    s.chat_id = Some(cid.clone());
                    hit = true;
                    break;
                }
            }
            hit
        };
        if matched {
            add_chat_to_config(state, &cid).await;
            send_message(
                conn,
                &cid,
                "✅ 配对成功！autopt 已获取到你的 Chat ID，现在可以接收通知了。",
            )
            .await;
            return;
        }
    }

    // 2) 指令（仅白名单 chat）
    match parse_command(text) {
        Cmd::Tunnel => {
            if !is_allowed(state, &cid).await {
                send_message(conn, &cid, "⛔ 未授权：该会话不在通知白名单内。").await;
                return;
            }
            send_message(conn, &cid, "⏳ 正在创建临时访问链接…").await;
            match create_tunnel(state).await {
                Ok((u, ttl)) => {
                    send_message(
                        conn,
                        &cid,
                        &format!("🔗 临时访问链接（约 {} 分钟后失效）：\n{}", ttl / 60, u),
                    )
                    .await
                }
                Err(e) => send_message(conn, &cid, &format!("❌ 创建失败：{e}")).await,
            }
        }
        Cmd::Help => {
            send_message(
                conn,
                &cid,
                "autopt bot：\n· 发送 6 位验证码完成配对\n· /tunnel 生成临时访问链接",
            )
            .await
        }
        Cmd::None => {}
    }
}

async fn is_allowed(state: &AppState, chat_id: &str) -> bool {
    let cfg = state.config.read().await;
    cfg.global.notifications.channels.iter().any(|ch| {
        ch.kind == "telegram"
            && ch
                .settings
                .get("chat_ids")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().any(|x| x.as_str() == Some(chat_id)))
                .unwrap_or(false)
    })
}

async fn add_chat_to_config(state: &AppState, chat_id: &str) {
    {
        let mut cfg = state.config.write().await;
        for ch in cfg.global.notifications.channels.iter_mut() {
            if ch.kind == "telegram" && ch.enabled {
                let obj = match ch.settings.as_object_mut() {
                    Some(o) => o,
                    None => continue,
                };
                let arr = obj
                    .entry("chat_ids".to_string())
                    .or_insert_with(|| Value::Array(vec![]));
                if let Some(a) = arr.as_array_mut() {
                    if !a.iter().any(|x| x.as_str() == Some(chat_id)) {
                        a.push(Value::String(chat_id.to_string()));
                    }
                }
            }
        }
    }
    let _ = state.save_config().await;
    // 仅重建出站渠道；不动入站监听（token 未变），避免自重启循环。
    state.rebuild_outbound().await;
}

async fn send_message(conn: &TgConn, chat_id: &str, text: &str) {
    let url = format!("{}/bot{}/sendMessage", conn.api_base, conn.token);
    let client = tg_client(conn.proxy.as_deref());
    let _ = client
        .post(&url)
        .form(&[("chat_id", chat_id), ("text", text)])
        .send()
        .await;
}

/// 用 cloudflared 创建一次性临时隧道，返回 (url, ttl_secs)。
pub async fn create_tunnel(state: &AppState) -> anyhow::Result<(String, u64)> {
    // 先关掉上一个隧道
    {
        let mut g = state.tg_tunnel.lock().await;
        if let Some(h) = g.take() {
            h.kill.abort();
        }
    }
    let addr = std::env::var("AUTOPT_ADDR").unwrap_or_else(|_| "127.0.0.1:18723".into());
    let port = addr.rsplit(':').next().unwrap_or("18723");
    let target = format!("http://127.0.0.1:{port}");

    let program = resolve_cloudflared();
    let mut child = TokioCommand::new(&program)
        .args(["tunnel", "--url", &target, "--no-autoupdate"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| anyhow::anyhow!("无法启动 cloudflared（{program}）: {e}"))?;

    use tokio::io::{AsyncBufReadExt, BufReader};
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| anyhow::anyhow!("无法读取 cloudflared 输出"))?;
    let mut lines = BufReader::new(stderr).lines();

    // 读到链接为止（限时）。
    let find = async {
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(u) = extract_tunnel_url(&line) {
                return Some(u);
            }
        }
        None
    };
    let url = match tokio::time::timeout(Duration::from_secs(30), find).await {
        Ok(Some(u)) => u,
        Ok(None) => anyhow::bail!("cloudflared 退出前未输出链接"),
        Err(_) => anyhow::bail!("cloudflared 超时未输出链接"),
    };

    let ttl = TUNNEL_TTL_SECS;
    // 关键：持续排空 cloudflared 的输出，否则管道写满/读端关闭会让其崩溃；
    // 同时在 TTL 到点后杀掉进程。
    let kill = tokio::spawn(async move {
        tokio::select! {
            _ = async { while let Ok(Some(_)) = lines.next_line().await {} } => {}
            _ = tokio::time::sleep(Duration::from_secs(ttl)) => { let _ = child.kill().await; }
        }
    });
    *state.tg_tunnel.lock().await = Some(TunnelHandle {
        url: url.clone(),
        expires_at: crate::util::now_secs() + ttl as i64,
        kill,
    });
    state.log("info", format!("已创建临时隧道（{}分钟）: {url}", ttl / 60));
    Ok((url, ttl))
}

/// 解析 cloudflared 可执行文件路径（无需用户额外下载）：
/// 1) 环境变量 `AUTOPT_CLOUDFLARED`；2) 数据目录；3) 与本程序同目录；
/// 4) 编译时嵌入（feature `embed-cloudflared`，运行时解包到数据目录）；5) PATH。
pub fn resolve_cloudflared() -> String {
    use std::path::Path;
    if let Ok(p) = std::env::var("AUTOPT_CLOUDFLARED") {
        if Path::new(&p).exists() {
            return p;
        }
    }
    let data = std::env::var("AUTOPT_DATA_DIR").unwrap_or_else(|_| "data".into());
    let exe = "cloudflared";
    let data_bin = format!("{data}/{exe}");
    if Path::new(&data_bin).exists() {
        return data_bin;
    }
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let sib = dir.join(exe);
            if sib.exists() {
                return sib.to_string_lossy().into_owned();
            }
        }
    }
    #[cfg(feature = "embed-cloudflared")]
    {
        if let Some(p) = extract_embedded_cloudflared(&data_bin) {
            return p;
        }
    }
    exe.to_string() // 退回 PATH
}

#[cfg(feature = "embed-cloudflared")]
fn extract_embedded_cloudflared(dest: &str) -> Option<String> {
    const BYTES: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/cloudflared"));
    if let Some(parent) = std::path::Path::new(dest).parent() {
        std::fs::create_dir_all(parent).ok();
    }
    std::fs::write(dest, BYTES).ok()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o755)).ok();
    }
    Some(dest.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_url() {
        let line = "2024-01-01 INF |  https://blue-fox-123.trycloudflare.com  |";
        assert_eq!(
            extract_tunnel_url(line),
            Some("https://blue-fox-123.trycloudflare.com".to_string())
        );
        assert_eq!(extract_tunnel_url("no url here"), None);
        assert_eq!(extract_tunnel_url("https://example.com/foo"), None);
    }

    #[test]
    fn command_parsing() {
        assert_eq!(parse_command("/tunnel"), Cmd::Tunnel);
        assert_eq!(parse_command("/tunnel@my_bot"), Cmd::Tunnel);
        assert_eq!(parse_command("/link please"), Cmd::Tunnel);
        assert_eq!(parse_command("/help"), Cmd::Help);
        assert_eq!(parse_command("/start"), Cmd::Help);
        assert_eq!(parse_command("hello"), Cmd::None);
        assert_eq!(parse_command("123456"), Cmd::None);
    }

    #[test]
    fn pair_code_detection() {
        assert!(is_pair_code("123456"));
        assert!(is_pair_code("  000000 "));
        assert!(!is_pair_code("12345"));
        assert!(!is_pair_code("12345a"));
        assert!(!is_pair_code("/tunnel"));
    }
}
