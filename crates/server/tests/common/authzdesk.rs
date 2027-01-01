//! 偽の authzdesk（同じ process の中に、127.0.0.1 の空いた port で立てる）。`POST /api/check-batch` に答え、
//! 受けた要求（header と本文）を残す。答え方は [`Mode`] で替える。
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use serde_json::{Value, json};

/// 偽の authzdesk が受ける使い手の鍵。
pub const KEY: &str = "test-app-key-0123456789";

/// 答え方。
#[derive(Clone, Debug)]
pub enum Mode {
    /// 付いている権限のとおりに答える。
    Normal,
    /// 誤りの状態で答える（restJson1 の誤りの形）。
    Status(u16),
    /// 答える前に待つ。
    Slow(Duration),
    /// 200 で、JSON でない本文を返す。
    Garbage,
    /// 問いの 1 つ目を、項目の誤り（`errors.unavailable`）で返す。
    ItemError,
    /// 問いより 1 つ少ない答えを返す。
    Short,
}

pub struct AuthzState {
    mode: Mutex<Mode>,
    /// 付いている権限（主体・関係・区分）。
    grants: Mutex<HashSet<(String, String, String)>>,
    /// 受けた要求（header と本文）。
    requests: Mutex<Vec<(HeaderMap, Value)>>,
}

/// 立てた偽の authzdesk。
pub struct FakeAuthzdesk {
    /// `http://127.0.0.1:<port>`。
    pub origin: String,
    state: Arc<AuthzState>,
}

impl FakeAuthzdesk {
    pub fn set(&self, mode: Mode) {
        *self.state.mode.lock().unwrap() = mode;
    }

    /// 権限を付ける。
    pub fn grant(&self, subject: &str, relation: &str, area: &str) {
        self.state.grants.lock().unwrap().insert((
            subject.to_owned(),
            relation.to_owned(),
            area.to_owned(),
        ));
    }

    /// 受けた要求（header と本文）。
    pub fn requests(&self) -> Vec<(HeaderMap, Value)> {
        self.state.requests.lock().unwrap().clone()
    }
}

/// 偽の authzdesk を立てる。
pub async fn start() -> FakeAuthzdesk {
    let state = Arc::new(AuthzState {
        mode: Mutex::new(Mode::Normal),
        grants: Mutex::new(HashSet::new()),
        requests: Mutex::new(Vec::new()),
    });
    let router = Router::new()
        .route("/api/check-batch", post(check_batch))
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    FakeAuthzdesk { origin, state }
}

fn fault(status: u16, kind: &'static str, code: &str) -> Response {
    (
        StatusCode::from_u16(status).unwrap(),
        [
            ("content-type", "application/json"),
            ("x-amzn-errortype", kind),
        ],
        json!({"message": code, "code": code}).to_string(),
    )
        .into_response()
}

async fn check_batch(
    State(state): State<Arc<AuthzState>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    state
        .requests
        .lock()
        .unwrap()
        .push((headers.clone(), request.clone()));
    let mode = state.mode.lock().unwrap().clone();
    match mode {
        Mode::Status(401) => return fault(401, "Unauthorized", "errors.unauthorized"),
        Mode::Status(403) => return fault(403, "Forbidden", "errors.host"),
        Mode::Status(status) => return fault(status, "Unavailable", "errors.unavailable"),
        Mode::Slow(wait) => tokio::time::sleep(wait).await,
        Mode::Garbage => {
            return ([("content-type", "application/json")], "not json").into_response();
        }
        Mode::Normal | Mode::ItemError | Mode::Short => {}
    }
    // 本物と同じ守り: 鍵と Host。
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    };
    if header("authorization") != format!("Bearer {KEY}") {
        return fault(401, "Unauthorized", "errors.unauthorized");
    }
    if header("host") != "127.0.0.1" {
        return fault(403, "Forbidden", "errors.host");
    }
    let grants = state.grants.lock().unwrap();
    let mut results: Vec<Value> = request["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|check| {
            let field = |name: &str| check[name].as_str().unwrap_or("").to_owned();
            json!({"allowed": grants.contains(&(field("subject"), field("relation"), field("area")))})
        })
        .collect();
    match mode {
        Mode::ItemError => {
            if let Some(first) = results.first_mut() {
                *first = json!({"error": {"code": "errors.unavailable", "message": "x"}});
            }
        }
        Mode::Short => {
            results.pop();
        }
        _ => {}
    }
    (
        [("content-type", "application/json")],
        json!({ "results": results }).to_string(),
    )
        .into_response()
}
