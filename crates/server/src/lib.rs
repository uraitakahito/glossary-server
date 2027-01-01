//! glossary-server の server。
//!
//! 定義（model/）から作った骨（crates/glossary-server-sdk/）に処理（handler）を入れ、守りの層（[`guard`]）を前に掛ける。
//! 画面は持たない（glossary-view が API を読んで描く）。
//! 読む操作と、取り込み（[`import`]）・控え（[`hand`]）のほかに、token の要る操作（[`gate`] を通る）を持つ:
//! token の主体を返す操作・用語集を作る操作・提案と決め（[`proposals`]）。
//! AI のメンバーが用語を読み、提案を出す MCP の口（[`mcp`]。`/mcp`）も、同じ守りの層の後ろに載せる。
mod authz;
mod caller;
pub mod config;
pub mod db;
mod errors;
pub mod gate;
mod generated;
mod glossaries;
mod guard;
mod hand;
mod identity;
pub mod import;
mod mcp;
mod page;
mod proposals;
mod terms;

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::middleware;
use glossary_server_sdk::error::GetHealthError;
use glossary_server_sdk::output::GetHealthOutput;
use glossary_server_sdk::{GlossaryServer, GlossaryServerConfig};
use tower_http::trace::{DefaultMakeSpan, DefaultOnResponse, TraceLayer};
use tracing::Level;

use crate::db::Db;
use crate::gate::Gate;
use crate::generated::Generated;

/// 1 つの問い合わせにかけてよい長さ。過ぎれば 503 `Unavailable` で返す。
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// 本文の上限（4 MiB）。超えれば 413 `PayloadTooLarge` で返す。
pub const BODY_LIMIT: usize = 4 * 1024 * 1024;

/// 動かす Router（時間切れは既定）。
pub fn app(db: Arc<Db>, gate: Arc<Gate>) -> Router {
    app_with(db, gate, REQUEST_TIMEOUT)
}

/// 動かす Router。DB と門は、どの handler も同じ物を使う。
pub fn app_with(db: Arc<Db>, gate: Arc<Gate>, timeout: Duration) -> Router {
    // handler に DB を渡す（どの操作も同じ形: 入力だけを受け、DB は閉じ込めた写しを使う）。
    macro_rules! with_db {
        ($handler:path) => {{
            let db = db.clone();
            move |input| $handler(db.clone(), input)
        }};
    }
    // token の要る操作には、門と、要求の token も渡す。
    macro_rules! with_gate {
        ($handler:path) => {{
            let db = db.clone();
            let gate = gate.clone();
            move |input, bearer| $handler(db.clone(), gate.clone(), input, bearer)
        }};
    }
    let generated = GlossaryServer::builder(GlossaryServerConfig::builder().build())
        .get_health(get_health)
        .list_glossaries(with_db!(glossaries::list_glossaries))
        .get_glossary(with_db!(glossaries::get_glossary))
        .list_glossary_revisions(with_db!(glossaries::list_glossary_revisions))
        .list_terms(with_db!(terms::list_terms))
        .get_term(with_db!(terms::get_term))
        .list_term_revisions(with_db!(terms::list_term_revisions))
        .get_term_revision(with_db!(terms::get_term_revision))
        .search_terms(with_db!(terms::search_terms))
        .get_caller(with_gate!(caller::get_caller))
        .create_glossary(with_gate!(glossaries::create_glossary))
        .list_proposals(with_db!(proposals::list_proposals))
        .get_proposal(with_db!(proposals::get_proposal))
        .put_proposal(with_gate!(proposals::put_proposal))
        .withdraw_proposal(with_gate!(proposals::withdraw_proposal))
        .approve_proposal(with_gate!(proposals::approve_proposal))
        .reject_proposal(with_gate!(proposals::reject_proposal))
        .build()
        .expect("どの操作にも handler がある");
    let api = hand::routes(db.clone())
        .fallback_service(Generated::new(generated))
        // token を取り出すだけ（確かめるのは、token の要る操作の handler）。
        .layer(middleware::from_fn(gate::bearer));
    // MCP の口の道具は、同じ process の中で上の API を呼ぶ。
    api.clone()
        .route_service("/mcp", mcp::service(api))
        .layer(middleware::from_fn(guard::limit))
        .layer(middleware::from_fn_with_state(timeout, guard::timeout))
        .layer(middleware::from_fn(guard::guard))
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(DefaultMakeSpan::new().level(Level::INFO))
                .on_response(DefaultOnResponse::new().level(Level::INFO)),
        )
        // 一番外に置く。guard が断った答えにも付く。
        .layer(middleware::from_fn(guard::stamp))
}

async fn get_health(
    _input: glossary_server_sdk::input::GetHealthInput,
) -> Result<GetHealthOutput, GetHealthError> {
    Ok(GetHealthOutput {
        status: "ok".to_owned(),
        version: env!("CARGO_PKG_VERSION").to_owned(),
        now: aws_smithy_types::DateTime::from(std::time::SystemTime::now()),
    })
}
