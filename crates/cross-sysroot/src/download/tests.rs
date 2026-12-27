use super::*;
use std::io::Write as _;
use std::net::TcpListener;
use std::thread;

fn spawn_http_server(status: &'static str, body: Vec<u8>) -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut req = [0u8; 1024];
            let _ = stream.read(&mut req);
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        }
    });
    (format!("http://{addr}/part.tar.xz"), handle)
}

#[test]
fn fetch_any_with_tries_in_order_and_stops_on_first_valid() {
    let urls = vec![
        "https://m1.example/a".to_string(),
        "https://m2.example/a".to_string(),
        "https://m3.example/a".to_string(),
    ];
    let mut seen = Vec::new();
    let (won, data) = fetch_any_with(
        &urls,
        |u| {
            seen.push(u.to_string());
            if u.contains("m1") {
                bail!("connection reset");
            }
            Ok(b"ok-bytes".to_vec())
        },
        |_, _| Ok(()),
    )
    .unwrap();
    assert_eq!(won, "https://m2.example/a");
    assert_eq!(data, b"ok-bytes");
    assert_eq!(seen, vec!["https://m1.example/a", "https://m2.example/a"]);
}

#[test]
fn fetch_any_with_falls_back_on_verification_failure() {
    let urls = vec![
        "https://corrupt.example/a".to_string(),
        "https://good.example/a".to_string(),
    ];
    let good = b"verified-payload".to_vec();
    let good_sha = crate::data::hex_sha256(&good);
    let (won, data) = fetch_any_with(
        &urls,
        |u| {
            if u.contains("corrupt") {
                Ok(b"tampered".to_vec())
            } else {
                Ok(good.clone())
            }
        },
        |u, bytes| verify_asset(u, bytes, &good_sha),
    )
    .unwrap();
    assert_eq!(won, "https://good.example/a");
    assert_eq!(data, good);
}

#[test]
fn fetch_any_with_aggregates_errors_and_rejects_empty() {
    assert!(fetch_any_with(&[], |_| Ok(vec![]), |_, _| Ok(())).is_err());

    let urls = vec![
        "https://m1.example/a".to_string(),
        "https://m2.example/a".to_string(),
    ];
    let err = fetch_any_with(&urls, |u| bail!("boom from {u}"), |_, _| Ok(()))
        .unwrap_err()
        .to_string();
    assert!(err.contains("all 2 download URL(s) failed"), "err={err}");
    assert!(err.contains("https://m1.example/a"), "err={err}");
    assert!(err.contains("https://m2.example/a"), "err={err}");
}

#[test]
fn fetch_any_and_verified_http_fallback() {
    let good = b"real header pack bytes".to_vec();
    let good_sha = crate::data::hex_sha256(&good).to_uppercase();

    let (u1, h1) = spawn_http_server("503 Service Unavailable", b"down".to_vec());
    let (u2, h2) = spawn_http_server("200 OK", b"corrupt payload".to_vec());
    let (u3, h3) = spawn_http_server("200 OK", good.clone());

    let (won, data) = fetch_any_verified(&[u1, u2, u3.clone()], Some(&good_sha)).unwrap();
    assert_eq!(won, u3);
    assert_eq!(data, good);
    h1.join().unwrap();
    h2.join().unwrap();
    h3.join().unwrap();

    // All mirrors bad checksum fails cleanly with the sha256 mismatch.
    let (b1, bh1) = spawn_http_server("200 OK", b"wrong-1".to_vec());
    let (b2, bh2) = spawn_http_server("200 OK", b"wrong-2".to_vec());
    let err = fetch_any_verified(&[b1.clone(), b2.clone()], Some(&good_sha))
        .unwrap_err()
        .to_string();
    assert!(err.contains(&b1), "err={err}");
    assert!(err.contains(&b2), "err={err}");
    assert!(err.contains(&good_sha), "err={err}");
    bh1.join().unwrap();
    bh2.join().unwrap();

    // Unverified fetch_any skips HTTP errors and returns first 200 payload.
    let (f1, fh1) = spawn_http_server("404 Not Found", b"nope".to_vec());
    let (f2, fh2) = spawn_http_server("200 OK", b"custom-pack".to_vec());
    let (won, data) = fetch_any(&[f1, f2.clone()]).unwrap();
    assert_eq!(won, f2);
    assert_eq!(data, b"custom-pack");
    fh1.join().unwrap();
    fh2.join().unwrap();
}
