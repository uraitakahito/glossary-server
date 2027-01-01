//! MCP の口（`/mcp`。Streamable HTTP）。AI のメンバーが、用語を読み、提案を出す道。
//!
//! - 道具は 4 つ: `get_term`・`search_terms`・`list_proposals`（読む。token は要らない）と `propose_term`
//!   （提案を出す。MCP の要求の `Authorization: Bearer <token>` が要る）。承認・却下・取り下げの道具は置かない。
//! - 道具は、同じ process の中で API の道（`/api/…`）を呼ぶ。引数の確かめ・権限・誤りの字は API と同じ物になる
//!   （MCP のための別の道を DB に持たない）。
//! - session は持たない（要求ごとに答える）。答えは JSON 1 つ（SSE の流れは使わない）。
//! - 守りの層（`Host`・`Origin`・本文の上限・時間切れ）は、API と同じ物が前に掛かる（[`crate::app_with`]）。
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::request::Parts;
use axum::http::{HeaderValue, Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    JsonObject, ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::{Value, json};
use tower::ServiceExt;

/// 1 度の `get_term` で読める用語の数の上限。
const GET_TERM_LIMIT: usize = 10;

/// `propose_term` が受ける種類（用語の提案だけ。用語集の表示名と説明を直す提案は API から出す）。
const TERM_KINDS: [&str; 4] = ["term_create", "term_update", "term_delete", "term_restore"];

const INSTRUCTIONS: &str = "用語集の正本（glossary-server）。get_term・search_terms で、承認された用語を読む。\
list_proposals で提案を見る。propose_term で、用語を作る・直す・消す・戻す提案を出す（承認されるまで、読む口の文は替わらない。\
承認は人がする）。";

/// `/mcp` に載せる service。`api` は、同じ process の中の API の道（token を取り出す層まで掛けた物）。
pub fn service(api: Router) -> StreamableHttpService<Tools, LocalSessionManager> {
    let config = StreamableHttpServerConfig::default()
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_sse_keep_alive(None);
    StreamableHttpService::new(
        move || Ok(Tools { api: api.clone() }),
        Arc::default(),
        config,
    )
}

/// 道具の並び。
fn tools() -> Vec<Tool> {
    fn schema(value: Value) -> Arc<JsonObject> {
        Arc::new(serde_json::from_value(value).unwrap_or_default())
    }
    let read = || ToolAnnotations::new().read_only(true).open_world(false);
    let page = json!({
        "maxResults": {"type": "integer", "minimum": 1, "maximum": 100, "description": "1 ページの数（既定 50）"},
        "nextToken": {"type": "string", "description": "次のページ。同じ絞りの前の答えの nextToken を渡す"},
    });
    let with_page = |mut properties: Value| {
        if let (Some(target), Some(page)) = (properties.as_object_mut(), page.as_object()) {
            target.extend(page.clone());
        }
        properties
    };
    vec![
        Tool::new(
            "get_term",
            "承認された用語を、FQN（<用語集>.<用語>。例 example.sample-term）で読む。1 度に 10 件まで。\
             無い用語は notFound に返す",
            schema(json!({
                "type": "object",
                "properties": {
                    "terms": {
                        "type": "array",
                        "items": {"type": "string"},
                        "minItems": 1,
                        "maxItems": GET_TERM_LIMIT,
                        "description": "用語の FQN の並び",
                    },
                },
                "required": ["terms"],
                "additionalProperties": false,
            })),
        )
        .with_annotations(read()),
        Tool::new(
            "search_terms",
            "承認された用語を探す・並べる。q を書けば、名・表示名・別名・説明から探す（glossary で用語集を絞れる）。\
             q を書かなければ、glossary の用語を名の順に並べる",
            schema(json!({
                "type": "object",
                "properties": with_page(json!({
                    "q": {"type": "string", "description": "探す字"},
                    "glossary": {"type": "string", "description": "用語集の名"},
                })),
                "additionalProperties": false,
            })),
        )
        .with_annotations(read()),
        Tool::new(
            "list_proposals",
            "提案を並べる（新しい順）。用語集・用語・状態で絞れる",
            schema(json!({
                "type": "object",
                "properties": with_page(json!({
                    "glossary": {"type": "string", "description": "用語集の名"},
                    "term": {"type": "string", "description": "用語の名（glossary と一緒に書く）"},
                    "status": {"type": "string", "enum": ["pending", "approved", "rejected", "withdrawn"]},
                })),
                "additionalProperties": false,
            })),
        )
        .with_annotations(read()),
        Tool::new(
            "propose_term",
            "用語を作る・直す・消す・戻す提案を出す（token が要る）。承認されるまで、読む口の文は替わらない。\
             直す・消す・戻す提案には、get_term で読んだ今のバージョンを baseVersion に書く。\
             答えを受け取れなかった時は、同じ id と同じ中身で送り直す（2 重には書かれない）",
            schema(json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "提案の id（英数字・_・- の 8〜64 字）。呼ぶ側が決める（例 UUID）。送り直す時は同じ id"},
                    "glossary": {"type": "string", "description": "用語集の名"},
                    "kind": {"type": "string", "enum": TERM_KINDS},
                    "term": {"type": "string", "description": "用語の名（FQN の後ろの部分）"},
                    "baseVersion": {"type": "string", "description": "もとにしたバージョン（例 0.3）。作る提案には書かない"},
                    "displayName": {"type": "string", "description": "表示名（作る・直す）"},
                    "description": {"type": "string", "description": "説明（作る・直す）"},
                    "synonyms": {"type": "array", "items": {"type": "string"}, "description": "別名（直す提案では必ず書く）"},
                    "reason": {"type": "string", "description": "提案の訳"},
                    "note": {"type": "string", "description": "名乗り（どの session が出したか。server は確かめない）"},
                },
                "required": ["id", "glossary", "kind", "term", "reason"],
                "additionalProperties": false,
            })),
        )
        .with_annotations(ToolAnnotations::new().read_only(false).idempotent(true).open_world(false)),
    ]
}

/// 道や query に置けない字を `%XX` にする。
fn encode(value: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// 引数の字の欄（無ければ `None`。字でなければ誤り）。
fn text<'a>(args: &'a JsonObject, name: &str) -> Result<Option<&'a str>, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value)),
        Some(_) => Err(format!("{name} は字で書く")),
    }
}

/// 引数から、名指した欄を query にする（字と数だけ）。
fn query(args: &JsonObject, names: &[&str]) -> Result<String, String> {
    let mut pairs = Vec::new();
    for name in names {
        let value = match args.get(*name) {
            None | Some(Value::Null) => continue,
            Some(Value::String(value)) => value.clone(),
            Some(Value::Number(value)) => value.to_string(),
            Some(_) => return Err(format!("{name} は字か数で書く")),
        };
        pairs.push(format!("{name}={}", encode(&value)));
    }
    Ok(if pairs.is_empty() {
        String::new()
    } else {
        format!("?{}", pairs.join("&"))
    })
}

/// API の断り（状態と、人に見せる字）。
struct Refusal {
    status: StatusCode,
    text: String,
}

/// MCP の道具の持ち主。
#[derive(Clone)]
pub struct Tools {
    api: Router,
}

impl Tools {
    /// 同じ process の中の API を呼ぶ。`bearer` は、MCP の要求に付いていた `Authorization`。
    async fn call(
        &self,
        method: Method,
        uri: &str,
        bearer: Option<&HeaderValue>,
        body: Option<&Value>,
    ) -> Result<Value, Refusal> {
        let internal = |what: &str| Refusal {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            text: format!("server の中で失敗した（{what}）"),
        };
        let mut request = Request::builder().method(method).uri(uri);
        if let Some(bearer) = bearer {
            request = request.header(header::AUTHORIZATION, bearer);
        }
        let body = match body {
            Some(value) => {
                request = request.header(header::CONTENT_TYPE, "application/json");
                Body::from(value.to_string())
            }
            None => Body::empty(),
        };
        let request = request.body(body).map_err(|_| internal("要求を作れない"))?;
        let response = match self.api.clone().oneshot(request).await {
            Ok(response) => response,
            Err(never) => match never {},
        };
        let status = response.status();
        let kind = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("Error")
            .to_owned();
        let bytes = response
            .into_body()
            .collect()
            .await
            .map_err(|_| internal("答えを読めない"))?
            .to_bytes();
        let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if status.is_success() {
            return Ok(value);
        }
        let message = value["message"].as_str().unwrap_or("（訳の字が無い）");
        Err(Refusal {
            status,
            text: format!("{} {kind}: {message}", status.as_u16()),
        })
    }

    async fn get(&self, uri: &str) -> Result<Value, String> {
        self.call(Method::GET, uri, None, None)
            .await
            .map_err(|refusal| refusal.text)
    }

    async fn get_term(&self, args: &JsonObject) -> Result<Value, String> {
        let names = args
            .get("terms")
            .and_then(Value::as_array)
            .ok_or("terms に、用語の FQN の並びを書く")?;
        if names.is_empty() || names.len() > GET_TERM_LIMIT {
            return Err(format!("terms は 1〜{GET_TERM_LIMIT} 件"));
        }
        let (mut terms, mut missing) = (Vec::new(), Vec::new());
        for name in names {
            let (glossary, term) = name
                .as_str()
                .and_then(|fqn| fqn.split_once('.'))
                .ok_or("terms の中身は、FQN（<用語集>.<用語>）の字で書く")?;
            let uri = format!(
                "/api/glossaries/{}/terms/{}",
                encode(glossary),
                encode(term)
            );
            match self.call(Method::GET, &uri, None, None).await {
                Ok(value) => terms.push(value["term"].clone()),
                Err(refusal) if refusal.status == StatusCode::NOT_FOUND => {
                    missing.push(name.clone());
                }
                Err(refusal) => return Err(refusal.text),
            }
        }
        Ok(json!({"terms": terms, "notFound": missing}))
    }

    async fn search_terms(&self, args: &JsonObject) -> Result<Value, String> {
        if text(args, "q")?.is_some() {
            let query = query(args, &["q", "glossary", "maxResults", "nextToken"])?;
            return self.get(&format!("/api/terms{query}")).await;
        }
        let glossary = text(args, "glossary")?.ok_or("q か glossary のどちらかを書く")?;
        let query = query(args, &["maxResults", "nextToken"])?;
        self.get(&format!(
            "/api/glossaries/{}/terms{query}",
            encode(glossary)
        ))
        .await
    }

    async fn list_proposals(&self, args: &JsonObject) -> Result<Value, String> {
        let query = query(
            args,
            &["glossary", "term", "status", "maxResults", "nextToken"],
        )?;
        self.get(&format!("/api/proposals{query}")).await
    }

    async fn propose_term(
        &self,
        args: &JsonObject,
        bearer: Option<&HeaderValue>,
    ) -> Result<Value, String> {
        let kind = text(args, "kind")?.unwrap_or_default();
        if !TERM_KINDS.contains(&kind) {
            return Err(format!("kind は {} のどれか", TERM_KINDS.join("・")));
        }
        // id は呼ぶ側が決める（server が作ると、答えを受け取れずに送り直した時に、同じ提案が 2 つできる）。
        let id = text(args, "id")?
            .ok_or("id を書く（提案の id。英数字・_・- の 8〜64 字。送り直す時は同じ id）")?
            .to_owned();
        let mut body = args.clone();
        body.remove("id");
        self.call(
            Method::PUT,
            &format!("/api/proposals/{}", encode(&id)),
            bearer,
            Some(&Value::Object(body)),
        )
        .await
        .map_err(|refusal| refusal.text)
    }
}

impl ServerHandler for Tools {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(
                "glossary-server",
                env!("CARGO_PKG_VERSION"),
            ))
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        Ok(ListToolsResult::with_all_items(tools()))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        tools().into_iter().find(|tool| tool.name == name)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let args = request.arguments.unwrap_or_default();
        // MCP の要求の Authorization を、書く道具がそのまま API に渡す（確かめるのは API）。
        let bearer = context
            .extensions
            .get::<Parts>()
            .and_then(|parts| parts.headers.get(header::AUTHORIZATION))
            .cloned();
        let result = match request.name.as_ref() {
            "get_term" => self.get_term(&args).await,
            "search_terms" => self.search_terms(&args).await,
            "list_proposals" => self.list_proposals(&args).await,
            "propose_term" => self.propose_term(&args, bearer.as_ref()).await,
            other => {
                return Err(ErrorData::invalid_params(
                    format!("道具 {other} は無い"),
                    None,
                ));
            }
        };
        // 道具が動いて断られた時は、呼んだ側が訳を読めるように、誤りの印の付いた結果で返す。
        Ok(match result {
            Ok(value) => CallToolResult::structured(value),
            Err(text) => CallToolResult::error(vec![ContentBlock::text(text)]),
        }
        .into())
    }
}
