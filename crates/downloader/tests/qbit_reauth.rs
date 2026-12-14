use autopt_downloader::{qbittorrent::QbitClient, Downloader};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn relogins_and_retries_after_forbidden_session() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let responses = [
            "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nSet-Cookie: SID=old; Path=/\r\nConnection: close\r\n\r\nOk.",
            "HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\nConnection: close\r\n\r\nForbidden",
            "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nSet-Cookie: SID=new; Path=/\r\nConnection: close\r\n\r\nOk.",
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]",
        ];
        let mut requests = Vec::new();
        for response in responses {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 1024];
            loop {
                let n = stream.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buf[..n]);
                if request.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            requests.push(String::from_utf8_lossy(&request).into_owned());
            stream.write_all(response.as_bytes()).await.unwrap();
        }
        requests
    });

    let client = QbitClient::connect("test", &format!("http://{addr}"), "user", "pass", None)
        .await
        .unwrap();
    assert!(client.list().await.unwrap().is_empty());

    let requests = server.await.unwrap();
    assert!(requests[0].starts_with("POST /api/v2/auth/login "));
    assert!(requests[1].starts_with("GET /api/v2/torrents/info "));
    assert!(requests[2].starts_with("POST /api/v2/auth/login "));
    assert!(requests[3].starts_with("GET /api/v2/torrents/info "));
    assert!(
        requests[3].contains("SID=new"),
        "retry must use refreshed session cookie"
    );
}

async fn exercise_queue_api(legacy: bool) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let mut responses = vec!["HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n"];
        if legacy {
            responses
                .push("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
        responses.extend(["HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"; 2]);
        let mut paths = vec![];
        for response in responses {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = vec![];
            let mut buf = [0u8; 1024];
            loop {
                let n = stream.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buf[..n]);
                if request.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            paths.push(
                String::from_utf8_lossy(&request)
                    .split("\r\n")
                    .next()
                    .unwrap()
                    .to_string(),
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        }
        paths
    });
    let client = QbitClient::connect("test", &format!("http://{addr}"), "user", "pass", None)
        .await
        .unwrap();
    client.set_paused(&["hash".into()], true).await.unwrap();
    client.set_paused(&["hash".into()], false).await.unwrap();
    let paths = server.await.unwrap();
    assert!(paths[1].starts_with("POST /api/v2/torrents/stop "));
    if legacy {
        assert!(paths[2].starts_with("POST /api/v2/torrents/pause "));
        assert!(paths[3].starts_with("POST /api/v2/torrents/resume "));
    } else {
        assert!(paths[2].starts_with("POST /api/v2/torrents/start "));
    }
}

#[tokio::test]
async fn queue_control_uses_qbit_five_start_stop() {
    exercise_queue_api(false).await;
}

#[tokio::test]
async fn queue_control_falls_back_and_remembers_qbit_four_pause_resume() {
    exercise_queue_api(true).await;
}
