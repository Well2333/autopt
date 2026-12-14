use autopt_core::model::DownloadSource;
use autopt_site::{mteam::MTeamAdapter, SiteAdapter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const TORRENT: &[u8] =
    b"d4:infod6:lengthi1e4:name1:x12:piece lengthi1e6:pieces20:01234567890123456789ee";
async fn exercise_download(
    payload: &[u8],
    declared_size: Option<usize>,
) -> anyhow::Result<DownloadSource> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let payload = payload.to_vec();
    let server = tokio::spawn(async move {
        let mut requests = Vec::new();
        for n in 0..2 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = vec![];
            let mut buf = [0u8; 4096];
            loop {
                let read = socket.read(&mut buf).await.unwrap();
                assert!(read > 0);
                request.extend_from_slice(&buf[..read]);
                if let Some(end) = request.windows(4).position(|b| b == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..end]);
                    let size = headers
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|n| n.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if request.len() >= end + 4 + size {
                        break;
                    }
                }
            }
            requests.push(String::from_utf8_lossy(&request).to_string());
            let body = if n == 0 {
                serde_json::to_vec(&serde_json::json!({"code":"0","data":format!("http://{addr}/download?sign=private-signature")})).unwrap()
            } else {
                payload.clone()
            };
            let length = if n == 0 {
                body.len()
            } else {
                declared_size.unwrap_or(body.len())
            };
            let header =
                format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n");
            socket.write_all(header.as_bytes()).await.unwrap();
            socket.write_all(&body).await.unwrap();
        }
        requests
    });
    let adapter =
        MTeamAdapter::with_base("private-api-key", &format!("http://{addr}"), None).unwrap();
    let result = adapter.gen_download("41").await;
    let requests = server.await.unwrap();
    assert!(requests[0].starts_with("POST /api/torrent/genDlToken "));
    assert!(requests[0].contains("private-api-key"));
    assert!(requests[1].starts_with("GET /download?sign=private-signature "));
    assert!(
        !requests[1].contains("private-api-key"),
        "signed-link request must not forward API credentials"
    );
    result
}

#[tokio::test]
async fn site_fetches_validated_bytes_instead_of_delegating_url_to_downloader() {
    let source = exercise_download(TORRENT, None).await.unwrap();
    let DownloadSource::Bytes(bytes) = source else {
        panic!("must upload bytes to downloader")
    };
    assert_eq!(bytes, TORRENT);
}
#[tokio::test]
async fn json_error_with_http_200_is_not_a_torrent_or_a_success() {
    let error = exercise_download(br#"{"code":"1","message":"expired"}"#, None)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("种子元数据无效"));
    assert!(!error.contains("private-signature") && !error.contains("private-api-key"));
}
#[tokio::test]
async fn rejects_oversize_before_reading_unbounded_body() {
    let error = exercise_download(b"", Some(autopt_core::metainfo::MAX_TORRENT_BYTES + 1))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("32MiB"));
}
