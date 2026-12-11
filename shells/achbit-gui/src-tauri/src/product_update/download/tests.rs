// Minisign fixture for b"update", signed version 99.0.0. Test key only.
const PUBLIC_KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IGxvY2FsIHRlc3Qgb25seQpSV1JoWTJoMFpYTjBNSmk2RlRrdTh4RkRZazlJN25QbkN3WFBlUnlKdHN1cUdtZ0wvcUdzLzRjawo=";
const SIGNATURE: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IGxvY2FsIHRlc3Qgb25seQpSVVJoWTJoMFpYTjBNUHU1RVRENHpwMlNTTTdiNUhqWVB5NHhnajRjek94TWMyNStlODBNNWtwWVY5TkdsNnp4dGpCSVZjdDNIT3lWTHk3VXdLbEtXN1dVMXBucm9zaE5JZzQ9CnRydXN0ZWQgY29tbWVudDogdGltZXN0YW1wOjAJZmlsZTpmaXh0dXJlLmJpbgl2ZXJzaW9uOjk5LjAuMAp3UE1TdGVPbDZEclc1Q0xSZkViQ2lNU1gva0Vwd3BBQmFydWdRSlNJclVuWkFDQlFmdFpsNXpuVktSblF4YXNGNXZYaEttNmIvS2ZWWG01czgwT2RCUT09Cg==";

use super::{fetch_with_delays, Error, Progress};
use serde_json::json;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use std::time::Duration;
use tauri::test::{mock_builder, mock_context, noop_assets};
use tauri_plugin_updater::UpdaterExt;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
};

const IDLE: Duration = Duration::from_millis(500);
const DELAYS: [Duration; 2] = [Duration::ZERO; 2];

#[derive(Clone, Copy)]
enum Asset {
    Slow,
    SilentBeforeHeaders,
    StallAfterBytes,
    Truncated,
    Valid,
    Corrupt,
    Missing,
}

fn run(
    assets: &[Asset],
    may_retry: impl Fn() -> bool,
) -> (tauri_plugin_updater::Result<Vec<u8>>, Vec<usize>, usize) {
    let mut context = mock_context(noop_assets());
    context.config_mut().plugins.0.insert(
        "updater".into(),
        json!({
            "pubkey": PUBLIC_KEY,
            "dangerousInsecureTransportProtocol": true,
            "requireSignedVersion": true
        }),
    );
    let app = mock_builder()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .build(context)
        .unwrap();
    tauri::async_runtime::block_on(async {
        let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", http.local_addr().unwrap());
        let target = tauri_plugin_updater::target().unwrap();
        let manifest = json!({
            "version": "99.0.0",
            "platforms": {(target): {"url": format!("{origin}/download"), "signature": SIGNATURE}}
        })
        .to_string();
        let updater = super::with_idle_timeout(
            app.updater_builder()
                .executable_path(std::env::current_exe().unwrap())
                .no_proxy()
                .timeout(Duration::from_secs(3))
                .endpoints(vec![format!("{origin}/latest.json").parse().unwrap()])
                .unwrap(),
            IDLE,
        )
        .build()
        .unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let tally = requests.clone();
        let cases = assets.to_vec();
        let server = tokio::spawn(async move {
            let mut handlers = tokio::task::JoinSet::new();
            loop {
                let (mut stream, _) = http.accept().await.unwrap();
                let mut lines = BufReader::new(&mut stream).lines();
                let request = lines.next_line().await.unwrap().unwrap();
                while !lines.next_line().await.unwrap().unwrap().is_empty() {}
                if request == "GET /latest.json HTTP/1.1" {
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{manifest}",
                        manifest.len()
                    );
                    stream.write_all(response.as_bytes()).await.unwrap();
                    continue;
                }
                if request == "GET /download HTTP/1.1" {
                    stream.write_all(b"HTTP/1.1 302 Found\r\nLocation: /asset\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
                    continue;
                }
                assert_eq!(request, "GET /asset HTTP/1.1");
                let attempt = tally.fetch_add(1, Ordering::SeqCst);
                let asset = cases.get(attempt).copied().unwrap_or(Asset::Missing);
                handlers.spawn(async move {
                    if matches!(asset, Asset::SilentBeforeHeaders) {
                        // Keep the socket open past the deadline without sending an EOF.
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        return;
                    }
                    if matches!(asset, Asset::Missing) {
                        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                        return;
                    }
                    stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\n").await.unwrap();
                    match asset {
                        Asset::Slow => {
                            for (index, byte) in b"update".iter().enumerate() {
                                if index > 0 {
                                    tokio::time::sleep(Duration::from_millis(150)).await;
                                }
                                stream.write_all(&[*byte]).await.unwrap();
                            }
                        }
                        Asset::StallAfterBytes | Asset::Truncated => {
                            stream.write_all(b"up").await.unwrap();
                            if matches!(asset, Asset::StallAfterBytes) {
                                tokio::time::sleep(Duration::from_secs(5)).await;
                            }
                        }
                        Asset::Valid => stream.write_all(b"update").await.unwrap(),
                        Asset::Corrupt => stream.write_all(b"broken").await.unwrap(),
                        Asset::SilentBeforeHeaders | Asset::Missing => unreachable!(),
                    }
                });
            }
        });
        let mut per_attempt = Vec::new();
        let update = updater.check().await.unwrap().unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(4),
            fetch_with_delays(
                &update,
                may_retry,
                |event| match event {
                    Progress::Started => per_attempt.push(0),
                    Progress::Chunk { length, total } => {
                        assert_eq!(total, Some(6));
                        *per_attempt.last_mut().unwrap() += length;
                    }
                },
                DELAYS,
            ),
        )
        .await;
        server.abort();
        assert!(server.await.unwrap_err().is_cancelled());
        (
            result.expect("download must finish within the outer test deadline"),
            per_attempt,
            requests.load(Ordering::SeqCst),
        )
    })
}

#[test]
fn slow_active_transfer_succeeds_beyond_the_idle_timeout() {
    let (result, bytes, attempts) = run(&[Asset::Slow], || true);
    assert_eq!(result.unwrap(), b"update");
    assert_eq!((bytes, attempts), (vec![6], 1));
}

#[test]
fn interrupted_download_retries_from_zero_and_verifies_the_complete_payload() {
    for (first, received) in [
        (Asset::SilentBeforeHeaders, 0),
        (Asset::StallAfterBytes, 2),
        (Asset::Truncated, 2),
    ] {
        let (result, bytes, attempts) = run(&[first, Asset::Valid], || true);
        assert_eq!(result.unwrap(), b"update");
        assert_eq!((bytes, attempts), (vec![received, 6], 2));
    }
}

#[test]
fn exhausted_idle_retries_return_the_timeout() {
    let (result, bytes, attempts) = run(&[Asset::StallAfterBytes; 3], || true);
    assert!(matches!(result, Err(Error::Reqwest(request)) if request.is_timeout()));
    assert_eq!((bytes, attempts), (vec![2, 2, 2], 3));
}

#[test]
fn disabled_automatic_retry_does_not_start_another_attempt() {
    let enabled = std::cell::Cell::new(true);
    let (result, bytes, attempts) =
        run(&[Asset::Truncated, Asset::Valid], || enabled.replace(false));
    assert!(matches!(result, Err(Error::Reqwest(_))));
    assert_eq!((bytes, attempts), (vec![2], 1));
}

#[test]
fn http_and_signature_failures_are_not_retried() {
    let (result, bytes, attempts) = run(&[Asset::Missing, Asset::Valid], || true);
    assert!(matches!(result, Err(Error::Network(_))));
    assert_eq!((bytes, attempts), (vec![0], 1));
    let (result, bytes, attempts) = run(&[Asset::Corrupt, Asset::Valid], || true);
    assert!(matches!(result, Err(Error::Minisign(_))));
    assert_eq!((bytes, attempts), (vec![6], 1));
}
