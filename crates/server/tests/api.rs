//! 道筋と DB の試験: 一時の DB を作り、Router に直に要求を通す。
// 試験の道具は、一時の folder を作る・消す・file の形を見るのに同期の std::fs を使う（clippy.toml の断りを外す）。
#![allow(clippy::disallowed_methods)]

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use axum::body::Body;
use axum::http::{Method, StatusCode};
use common::{App, TempDir};
use glossary_server::db::Db;

#[tokio::test]
async fn healthz_answers_with_version() {
    let app = App::new().await;
    let (status, _, body) = app
        .send(
            Method::GET,
            "/healthz",
            Some("127.0.0.1:8815"),
            None,
            Body::empty(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");
    assert_eq!(body["version"], env!("CARGO_PKG_VERSION"));
    assert!(body["now"].as_str().is_some_and(|s| s.ends_with('Z')));
}

#[tokio::test]
async fn other_hosts_are_forbidden() {
    let app = App::new().await;
    for host in [
        Some("glossary-server.box:8080"),
        Some("example.com"),
        Some("127.0.0.1.example.com"),
        None,
    ] {
        let (status, kind, _) = app
            .send(Method::GET, "/healthz", host, None, Body::empty())
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{host:?}");
        assert_eq!(kind.as_deref(), Some("Forbidden"));
    }
    let (status, _, _) = app
        .send(
            Method::GET,
            "/healthz",
            Some("localhost:8815"),
            None,
            Body::empty(),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn writes_from_pages_are_forbidden() {
    let app = App::new().await;
    let (status, kind, _) = app
        .send(
            Method::POST,
            "/healthz",
            Some("127.0.0.1"),
            Some("http://example.com"),
            Body::empty(),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(kind.as_deref(), Some("Forbidden"));
}

#[tokio::test]
async fn large_bodies_are_refused() {
    let app = App::new().await;
    let body = Body::from(vec![b' '; glossary_server::BODY_LIMIT + 1]);
    let (status, kind, _) = app
        .send(Method::POST, "/healthz", Some("127.0.0.1"), None, body)
        .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(kind.as_deref(), Some("PayloadTooLarge"));
}

/// DB と WAL・共有の記憶の file が、持ち主だけの形（600）で作られる。前に 644 で在った file も 600 に直す。
#[tokio::test]
async fn db_files_are_owner_only() {
    let dir = TempDir::new();
    let path = dir.0.join("glossary-server.db");
    let db = Db::open(&path).await.expect("DB を開く");
    for suffix in ["", "-wal", "-shm"] {
        let file = PathBuf::from(format!("{}{suffix}", path.display()));
        let mode = std::fs::metadata(&file)
            .expect("file が在る")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "{}", file.display());
    }
    db.close().await;

    let old = dir.0.join("old.db");
    std::fs::write(&old, b"").expect("空の file を置く");
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o644)).expect("644 にする");
    let db = Db::open(&old).await.expect("644 の DB を開く");
    let mode = std::fs::metadata(&old)
        .expect("file が在る")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    db.close().await;
}

/// 開き直しても移行は 1 度だけ流れ、表がそろう。
#[tokio::test]
async fn migrations_run_once() {
    let dir = TempDir::new();
    let path = dir.0.join("glossary-server.db");
    Db::open(&path).await.expect("1 度目").close().await;
    Db::open(&path).await.expect("2 度目").close().await;
}
