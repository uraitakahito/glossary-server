//! MCP の口（`/mcp`）: initialize・tools/list・tools/call。偽の IdP と偽の authzdesk を相手にする。
mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use common::authzdesk::{self, FakeAuthzdesk};
use common::idp::{self, FakeIdp};
use common::{App, read};
use glossary_server::config::AccessSettings;
use glossary_server::gate::Gate;
use glossary_server::import::import;
use http_body_util::BodyExt;
use serde_json::{Value, json};

/// 編集者（`example` に提案できる）。
const EDITOR: (&str, &str) = ("00000000-0000-4000-8000-000000000001", "glossary-writer");

const EXAMPLE: &str = r#"[
    {"fullyQualifiedName": "example.sample-term", "name": "sample-term", "displayName": "見本の用語",
     "status": "Approved", "version": "0.3", "synonyms": ["見本"], "description": "作り物の用語。"},
    {"fullyQualifiedName": "example.alpha-term", "name": "alpha-term", "displayName": "初めの用語",
     "status": "Approved", "version": "1.0", "synonyms": [], "description": "もう 1 つの作り物の用語。"}
]"#;

struct World {
    app: App,
    _idp: FakeIdp,
    _authz: FakeAuthzdesk,
}

async fn world() -> World {
    let idp = idp::start().await;
    let authz = authzdesk::start().await;
    let settings = AccessSettings {
        issuer: idp::ISSUER.to_owned(),
        backchannel: idp.backchannel(),
        client_ids: vec![idp::CLIENT_ID.to_owned()],
        authzdesk_url: authz.origin.clone(),
        authzdesk_key_file: "（試験では読まない）".to_owned(),
        tenant: "glossary/default".to_owned(),
        approve_relation: "can_manage".to_owned(),
    };
    let gate = Gate::open(&settings, authzdesk::KEY, Duration::from_millis(400)).expect("門を作る");
    let app = App::with_gate(gate).await;
    import(
        &app.db,
        "example",
        "見本の用語集",
        "作り物の用語集。",
        EXAMPLE.as_bytes(),
    )
    .await
    .expect("取り込む");
    authz.grant(
        &format!("user:idp/{}", EDITOR.0),
        "can_edit",
        "glossary/default/example",
    );
    World {
        app,
        _idp: idp,
        _authz: authz,
    }
}

impl World {
    /// `/mcp` に JSON-RPC の要求を 1 つ送り、状態と答えの JSON を返す。
    async fn rpc(&self, body: &Value, token: Option<&str>) -> (StatusCode, Value) {
        let mut request = Request::builder()
            .method(Method::POST)
            .uri("/mcp")
            .header("host", "127.0.0.1:8815")
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream");
        if let Some(token) = token {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        let response = self
            .app
            .answer(request.body(Body::from(body.to_string())).unwrap())
            .await;
        let status = response.status();
        let kind = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        if bytes.is_empty() {
            return (status, Value::Null);
        }
        assert!(
            !status.is_success() || kind.starts_with("application/json"),
            "答えは JSON 1 つ（SSE でない）: {kind}"
        );
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// 道具を呼び、結果（`result`）を返す。
    async fn tool(&self, name: &str, arguments: Value, token: Option<&str>) -> Value {
        let (status, answer) = self
            .rpc(
                &json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
                        "params": {"name": name, "arguments": arguments}}),
                token,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        assert_eq!(answer["id"], 7, "{answer}");
        answer["result"].clone()
    }
}

/// 誤りの印の付いた結果の字。
fn refusal(result: &Value) -> String {
    assert_eq!(result["isError"], true, "{result}");
    result["content"][0]["text"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn initialize_と_tools_list_に答える() {
    let w = world().await;
    let (status, answer) = w
        .rpc(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "example-client", "version": "0.0.0"},
            }}),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let result = &answer["result"];
    assert_eq!(result["protocolVersion"], "2025-06-18");
    assert_eq!(result["serverInfo"]["name"], "glossary-server");
    assert_eq!(result["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(result["capabilities"]["tools"].is_object(), "{result}");

    // initialize の後の知らせは、受けるだけ（202）。session は持たない。
    let (status, _) = w
        .rpc(
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);

    let (status, answer) = w
        .rpc(
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let tools = answer["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        ["get_term", "search_terms", "list_proposals", "propose_term"]
    );
    // 承認・却下・取り下げの道具は置かない。
    assert!(
        !names
            .iter()
            .any(|n| n.contains("approve") || n.contains("reject"))
    );
    for tool in tools {
        assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
        assert!(tool["description"].as_str().is_some_and(|d| !d.is_empty()));
    }
    assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
    assert_eq!(tools[3]["annotations"]["readOnlyHint"], false);
}

#[tokio::test]
async fn 読む道具は_token_無しで_承認された文を返す() {
    let w = world().await;
    let result = w
        .tool(
            "get_term",
            json!({"terms": ["example.sample-term", "example.no-such-term", "example.alpha-term"]}),
            None,
        )
        .await;
    assert_eq!(result["isError"], false, "{result}");
    let got = &result["structuredContent"];
    assert_eq!(got["terms"][0]["fullyQualifiedName"], "example.sample-term");
    assert_eq!(got["terms"][0]["version"], "0.3");
    assert_eq!(got["terms"][1]["name"], "alpha-term");
    assert_eq!(got["notFound"], json!(["example.no-such-term"]));
    // 字の中身（content）にも、同じ JSON が入る。
    let text: Value = serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(&text, got);

    // 探す・並べる。
    let result = w.tool("search_terms", json!({"q": "見本"}), None).await;
    assert_eq!(
        result["structuredContent"]["terms"][0]["name"], "sample-term",
        "{result}"
    );
    let result = w
        .tool(
            "search_terms",
            json!({"glossary": "example", "maxResults": 1}),
            None,
        )
        .await;
    let listed = &result["structuredContent"];
    assert_eq!(listed["terms"].as_array().unwrap().len(), 1, "{result}");
    assert_eq!(listed["terms"][0]["name"], "alpha-term");
    let result = w
        .tool(
            "search_terms",
            json!({"glossary": "example", "maxResults": 1, "nextToken": listed["nextToken"]}),
            None,
        )
        .await;
    assert_eq!(
        result["structuredContent"]["terms"][0]["name"],
        "sample-term"
    );

    let result = w.tool("list_proposals", json!({}), None).await;
    assert_eq!(
        result["structuredContent"]["proposals"],
        json!([]),
        "{result}"
    );

    // 断りは、誤りの印の付いた結果で、API の訳の字を返す。
    let text = refusal(&w.tool("get_term", json!({"terms": []}), None).await);
    assert!(text.contains("1〜10 件"), "{text}");
    let eleven: Vec<String> = (0..11).map(|i| format!("example.term-{i}")).collect();
    refusal(&w.tool("get_term", json!({"terms": eleven}), None).await);
    let text = refusal(&w.tool("get_term", json!({"terms": ["no-dot"]}), None).await);
    assert!(text.contains("FQN"), "{text}");
    let text = refusal(&w.tool("search_terms", json!({}), None).await);
    assert!(text.contains("q か glossary"), "{text}");
    let text = refusal(
        &w.tool("search_terms", json!({"glossary": "no-such"}), None)
            .await,
    );
    assert!(text.starts_with("404 NotFound: "), "{text}");
    let text = refusal(
        &w.tool("list_proposals", json!({"status": "unknown"}), None)
            .await,
    );
    assert!(text.starts_with("400 "), "{text}");
    // 道の字は包む（ほかの道へは届かない）。
    let text = refusal(
        &w.tool(
            "search_terms",
            json!({"glossary": "example/terms/sample-term/revisions?x="}),
            None,
        )
        .await,
    );
    assert!(
        text.starts_with("400 ") || text.starts_with("404 "),
        "{text}"
    );

    // 無い道具は、JSON-RPC の誤り。
    let (status, answer) = w
        .rpc(
            &json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call",
                    "params": {"name": "approve_proposal", "arguments": {}}}),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert!(answer["error"]["code"].is_i64(), "{answer}");
}

#[tokio::test]
async fn propose_term_は_token_が無ければ断り_在れば提案になる() {
    let w = world().await;
    let proposal = json!({
        "id": "proposal-0001",
        "glossary": "example",
        "kind": "term_update",
        "term": "sample-term",
        "baseVersion": "0.3",
        "displayName": "見本の用語",
        "description": "直した説明。",
        "synonyms": ["見本"],
        "reason": "説明を足す",
        "note": "session example-1",
    });

    // token が無ければ、API の 401 の訳で断り、何も書かない。
    let text = refusal(&w.tool("propose_term", proposal.clone(), None).await);
    assert!(text.starts_with("401 Unauthorized: "), "{text}");
    let text = refusal(
        &w.tool("propose_term", proposal.clone(), Some("not-a-token"))
            .await,
    );
    assert!(text.starts_with("401 "), "{text}");
    let (status, _, body) = w.app.get("/api/proposals").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["proposals"], json!([]));

    // token が在れば、提案になる（承認待ち。読む口の文は替わらない）。
    let token = idp::good_token(EDITOR.0, EDITOR.1);
    let result = w.tool("propose_term", proposal.clone(), Some(&token)).await;
    assert_eq!(result["isError"], false, "{result}");
    let made = &result["structuredContent"]["proposal"];
    assert_eq!(made["id"], "proposal-0001");
    assert_eq!(made["status"], "pending");
    assert_eq!(made["proposer"]["username"], "glossary-writer");
    assert_eq!(made["note"], "session example-1");
    let (_, _, term) = w.app.get("/api/glossaries/example/terms/sample-term").await;
    assert_eq!(term["term"]["description"], "作り物の用語。");

    // 同じ id・同じ中身の送り直しは、同じ提案を返す。list_proposals にも 1 件だけ出る。
    let again = w.tool("propose_term", proposal.clone(), Some(&token)).await;
    assert_eq!(again["structuredContent"]["proposal"], *made);
    let listed = w
        .tool(
            "list_proposals",
            json!({"glossary": "example", "status": "pending"}),
            None,
        )
        .await;
    let listed = listed["structuredContent"]["proposals"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["id"], "proposal-0001");

    // id は呼ぶ側が決める（書かなければ断り、何も書かない）。
    let mut create = json!({
        "glossary": "example", "kind": "term_create", "term": "new-term",
        "displayName": "新しい用語", "description": "作る用語。", "reason": "足す",
    });
    let text = refusal(&w.tool("propose_term", create.clone(), Some(&token)).await);
    assert!(text.contains("id を書く"), "{text}");
    create["id"] = json!("proposal-0003");
    let result = w.tool("propose_term", create.clone(), Some(&token)).await;
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(
        result["structuredContent"]["proposal"]["id"],
        "proposal-0003"
    );
    // 見えない字（tag の字）で運んだ字は、API の断りで返る。
    let mut hidden = create.clone();
    hidden["id"] = json!("proposal-0004");
    hidden["description"] = json!("作る用語。\u{e0041}\u{e0042}");
    let text = refusal(&w.tool("propose_term", hidden, Some(&token)).await);
    assert!(
        text.starts_with("400 ") && text.contains("U+E0041"),
        "{text}"
    );
    let (_, _, body) = w.app.get("/api/proposals").await;
    assert_eq!(body["proposals"].as_array().unwrap().len(), 2, "{body}");

    // 用語集を直す提案は、この道具では出せない。API の断り（欄・バージョン）は、訳の字で返す。
    create["kind"] = json!("glossary_update");
    let text = refusal(&w.tool("propose_term", create, Some(&token)).await);
    assert!(text.contains("term_create"), "{text}");
    let mut stale = proposal.clone();
    stale["id"] = json!("proposal-0002");
    stale["baseVersion"] = json!("0.2");
    let text = refusal(&w.tool("propose_term", stale, Some(&token)).await);
    assert!(text.starts_with("409 Conflict: "), "{text}");
}

#[tokio::test]
async fn mcp_の口にも_守りの層が掛かる() {
    let w = world().await;
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).to_string();
    let post = |host: &str, origin: Option<&str>| {
        let mut request = Request::builder()
            .method(Method::POST)
            .uri("/mcp")
            .header("host", host)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream");
        if let Some(origin) = origin {
            request = request.header("origin", origin);
        }
        request.body(Body::from(list.clone())).unwrap()
    };
    // Host が 127.0.0.1・localhost でない要求と、browser の中のページからの要求は断る。
    let (status, kind, _) = read(w.app.answer(post("glossary-server.box:8080", None)).await).await;
    assert_eq!(
        (status, kind.as_deref()),
        (StatusCode::FORBIDDEN, Some("Forbidden"))
    );
    let (status, kind, _) = read(
        w.app
            .answer(post("127.0.0.1:8815", Some("http://example.com")))
            .await,
    )
    .await;
    assert_eq!(
        (status, kind.as_deref()),
        (StatusCode::FORBIDDEN, Some("Forbidden"))
    );
    let response = w.app.answer(post("localhost:8815", None)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");

    // 流れ（GET）と session を閉じる要求（DELETE）は持たない。
    for method in [Method::GET, Method::DELETE] {
        let request = Request::builder()
            .method(method.clone())
            .uri("/mcp")
            .header("host", "127.0.0.1:8815")
            .header("accept", "text/event-stream")
            .body(Body::empty())
            .unwrap();
        let response = w.app.answer(request).await;
        assert_eq!(
            response.status(),
            StatusCode::METHOD_NOT_ALLOWED,
            "{method}"
        );
    }
}
