//! 試験の道具: 一時の DB を作り、Router に直に要求を通す（どの試験の file も使う）。
// 試験の道具は、一時の folder を作る・消すのに同期の std::fs を使う（clippy.toml の断りを外す）。
// 試験の file ごとに使う物が違うので、使わない物の注意も外す。
#![allow(clippy::disallowed_methods, dead_code)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use glossary_server::app;
use glossary_server::db::Db;
use glossary_server::gate::Gate;
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

pub mod authzdesk;
pub mod idp;

/// 一時の folder。落とすと消す。
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> TempDir {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "glossary-server-test-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("一時の folder を作る");
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 一時の DB と、それを読む Router。
pub struct App {
    pub router: Router,
    pub db: Arc<Db>,
    pub dir: TempDir,
}

impl App {
    /// 書く口の設定の無い server。
    pub async fn new() -> App {
        App::with_gate(Gate::closed()).await
    }

    pub async fn with_gate(gate: Gate) -> App {
        let dir = TempDir::new();
        let db = Arc::new(
            Db::open(&dir.0.join("glossary-server.db"))
                .await
                .expect("DB を開く"),
        );
        App {
            router: app(db.clone(), Arc::new(gate)),
            db,
            dir,
        }
    }

    pub async fn send(
        &self,
        method: Method,
        uri: &str,
        host: Option<&str>,
        origin: Option<&str>,
        body: Body,
    ) -> (StatusCode, Option<String>, Value) {
        let mut request = Request::builder().method(method).uri(uri);
        if let Some(host) = host {
            request = request.header("host", host);
        }
        if let Some(origin) = origin {
            request = request.header("origin", origin);
        }
        let response = self.answer(request.body(body).expect("要求を作る")).await;
        read(response).await
    }

    /// 要求をそのまま通す。
    pub async fn answer(&self, request: Request<Body>) -> axum::response::Response {
        self.router.clone().oneshot(request).await.expect("答える")
    }
}

/// 答えを、状態・誤りの型の名・本文の JSON に読む。
pub async fn read(response: axum::response::Response) -> (StatusCode, Option<String>, Value) {
    let status = response.status();
    let kind = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("本文を読む")
        .to_bytes();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("本文が JSON")
    };
    (status, kind, value)
}

impl App {
    /// `GET` を、許された Host で送る。
    pub async fn get(&self, uri: &str) -> (StatusCode, Option<String>, Value) {
        self.send(
            Method::GET,
            uri,
            Some("127.0.0.1:8815"),
            None,
            Body::empty(),
        )
        .await
    }
}
