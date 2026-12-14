use autopt_downloader::{qbittorrent::QbitClient, AddOpts, Downloader, Source};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn exercise_add(mode: &str) -> anyhow::Result<Option<String>> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mode = mode.to_string();
    let server = tokio::spawn(async move {
        let mut requests = Vec::new();
        let polls = if mode == "empty" || mode == "foreign" {
            6
        } else if mode == "delayed" {
            2
        } else {
            1
        };
        for n in 0..(2 + polls) {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![];
            let mut buf = [0u8; 4096];
            loop {
                let count = stream.read(&mut buf).await.unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buf[..count]);
                if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..end]);
                    let length = headers
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|n| n.trim().parse::<usize>().unwrap())
                        })
                        .unwrap_or(0);
                    if request.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            requests.push(String::from_utf8_lossy(&request).into_owned());
            let body = match n {
                0 | 1 => "Ok.",
                2 if mode == "delayed" => "[]",
                _ if mode == "empty" => "[]",
                _ if mode == "foreign" => r#"[{"hash":"expected","tags":""}]"#,
                _ => r#"[{"hash":"expected","tags":"autopt, autopt:up"}]"#,
            };
            let response = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{body}", body.len());
            stream.write_all(response.as_bytes()).await.unwrap();
        }
        requests
    });
    let client = QbitClient::connect("test", &format!("http://{addr}"), "user", "pass", None)
        .await
        .unwrap();
    let result = client
        .add(
            Source::Bytes(b"fixture.torrent".to_vec()),
            &AddOpts {
                tags: vec!["autopt".into(), "autopt:up".into()],
                paused: true,
                expected_hashes: vec!["expected".into(), "alternative-v2".into()],
                ..Default::default()
            },
        )
        .await;
    let requests = server.await.unwrap();
    assert!(requests[1].starts_with("POST /api/v2/torrents/add "));
    for field in ["torrents", "paused", "stopped"] {
        assert!(requests[1].contains(&format!("name=\"{field}\"")));
    }
    assert!(!requests[1].contains("name=\"urls\""));
    for request in &requests[2..] {
        assert!(
            request.starts_with("GET /api/v2/torrents/info?hashes=expected%7Calternative-v2 "),
            "only inspect submitted hashes"
        );
    }
    result
}
#[tokio::test]
async fn confirms_uploaded_bytes_and_awaits_delayed_load() {
    assert_eq!(
        exercise_add("delayed").await.unwrap(),
        Some("expected".into())
    );
}
#[tokio::test]
async fn http_ok_without_loaded_torrent_is_failure() {
    assert!(exercise_add("empty")
        .await
        .unwrap_err()
        .to_string()
        .contains("未载入预期种子"));
}
#[tokio::test]
async fn existing_unmanaged_copy_is_not_claimed_as_success() {
    assert!(exercise_add("foreign").await.is_err());
}
