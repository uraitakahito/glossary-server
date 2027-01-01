//! glossary-server の server。
//!
//! 定義（model/）から作った骨（crates/glossary-server-sdk/）に処理（handler）を入れ、守りの層（[`guard`]）を前に掛ける。
//! 画面は持たない（glossary-view が API を読んで描く）。
//! 用語集と用語の操作は、後の段で足す。
pub mod db;
mod errors;
mod generated;
mod guard;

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
use crate::generated::Generated;

/// 1 つの問い合わせにかけてよい長さ。過ぎれば 503 `Unavailable` で返す。
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

/// 本文の上限（4 MiB）。超えれば 413 `PayloadTooLarge` で返す。
pub const BODY_LIMIT: usize = 4 * 1024 * 1024;

/// 動かす Router（時間切れは既定）。
pub fn app(db: Arc<Db>) -> Router {
    app_with(db, REQUEST_TIMEOUT)
}

/// 動かす Router。DB は、どの handler も同じ物を使う。
pub fn app_with(_db: Arc<Db>, timeout: Duration) -> Router {
    let generated = GlossaryServer::builder(GlossaryServerConfig::builder().build())
        .get_health(get_health)
        .build()
        .expect("どの操作にも handler がある");
    Router::new()
        .fallback_service(Generated::new(generated))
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
