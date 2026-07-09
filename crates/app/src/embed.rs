//! 把构建好的前端嵌入单一二进制（spec §14）。

use axum::http::{header, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "../../web/dist"]
struct Assets;

/// 静态资源处理：
/// - 命中：带正确缓存头返回。`index.html` 用 `no-cache`（防止浏览器缓存到旧版 index 而它指向已不存在的
///   hash 资源 → 白屏）；带内容 hash 的资源用长期 `immutable` 强缓存。
/// - 未命中且路径含扩展名（看起来是静态文件，如 .js/.css）：返回 **404**，**绝不**回退 HTML
///   （否则浏览器拿到 HTML 当 JS 执行 → 白屏，正是旧实现的坑）。
/// - 未命中且无扩展名（前端路由）：回退 SPA `index.html`（同样 `no-cache`）。
pub async fn static_handler(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    let path = if path.is_empty() { "index.html" } else { path };

    if let Some(content) = Assets::get(path) {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        let cache = if path == "index.html" {
            "no-cache"
        } else {
            "public, max-age=31536000, immutable"
        };
        return (
            [
                (header::CONTENT_TYPE, mime.as_ref()),
                (header::CACHE_CONTROL, cache),
            ],
            content.data,
        )
            .into_response();
    }

    // 缺失的「静态文件」（路径含扩展名）→ 真 404，不能回退 HTML。
    if path.contains('.') {
        return (StatusCode::NOT_FOUND, "未找到").into_response();
    }

    // 无扩展名 → 视为前端路由，回退 SPA index.html。
    match Assets::get("index.html") {
        Some(content) => (
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-cache"),
            ],
            content.data,
        )
            .into_response(),
        None => (StatusCode::NOT_FOUND, "WebUI 未构建（运行 bun run build）").into_response(),
    }
}
