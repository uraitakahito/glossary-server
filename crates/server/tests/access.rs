//! 身元と権限: token の確かめ（偽の IdP）と、権限の問い（偽の authzdesk）。`GET /api/caller` を通して見る。
mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::authzdesk::{self, FakeAuthzdesk, Mode};
use common::idp::{self, FakeIdp};
use common::{App, read};
use glossary_server::config::AccessSettings;
use glossary_server::gate::Gate;
use glossary_server::import::import;
use serde_json::{Value, json};

/// 作り物の人（sub と名）。
const EDITOR: (&str, &str) = ("00000000-0000-4000-8000-000000000001", "editor");
const MANAGER: (&str, &str) = ("00000000-0000-4000-8000-000000000002", "manager");

/// IdP・authzdesk への 1 度の問いの上限（試験では短くする）。
const TIMEOUT: Duration = Duration::from_millis(400);

struct World {
    app: App,
    idp: FakeIdp,
    authz: FakeAuthzdesk,
}

fn settings(idp: &FakeIdp, authzdesk_url: &str) -> AccessSettings {
    AccessSettings {
        issuer: idp::ISSUER.to_owned(),
        backchannel: idp.backchannel(),
        client_ids: vec![idp::CLIENT_ID.to_owned(), idp::SECOND_CLIENT_ID.to_owned()],
        authzdesk_url: authzdesk_url.to_owned(),
        authzdesk_key_file: "（試験では読まない）".to_owned(),
        tenant: "glossary/default".to_owned(),
        approve_relation: "can_manage".to_owned(),
    }
}

/// 偽の IdP・偽の authzdesk と、用語集 `alpha`・`example` を持つ server。
/// 編集者は `example` に提案でき、管理者は両方に提案も承認もできる。
async fn world() -> World {
    let idp = idp::start().await;
    let authz = authzdesk::start().await;
    let gate =
        Gate::open(&settings(&idp, &authz.origin), authzdesk::KEY, TIMEOUT).expect("門を作る");
    let app = App::with_gate(gate).await;
    for glossary in ["example", "alpha"] {
        import(&app.db, glossary, glossary, "", b"[]")
            .await
            .expect("取り込む");
    }
    authz.grant(&subject(EDITOR), "can_edit", "glossary/default/example");
    for glossary in ["alpha", "example"] {
        for relation in ["can_edit", "can_manage"] {
            authz.grant(
                &subject(MANAGER),
                relation,
                &format!("glossary/default/{glossary}"),
            );
        }
    }
    World { app, idp, authz }
}

fn subject(person: (&str, &str)) -> String {
    format!("user:idp/{}", person.0)
}

impl World {
    /// `GET /api/caller` を、`Authorization` の値を付けて送る。
    async fn caller_with(&self, authorization: Option<&str>) -> axum::response::Response {
        let mut request = Request::builder()
            .uri("/api/caller")
            .header("host", "127.0.0.1:8815");
        if let Some(value) = authorization {
            request = request.header("authorization", value);
        }
        self.app
            .answer(request.body(Body::empty()).expect("要求を作る"))
            .await
    }

    async fn caller(&self, token: &str) -> (StatusCode, Option<String>, Value) {
        read(self.caller_with(Some(&format!("Bearer {token}"))).await).await
    }
}

#[tokio::test]
async fn token_の主体と_用語集ごとにできる事を返す() {
    let w = world().await;
    let (status, _, body) = w.caller(&idp::good_token(EDITOR.0, EDITOR.1)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body,
        json!({
            "subject": subject(EDITOR),
            "username": "editor",
            "issuer": idp::ISSUER,
            "glossaries": [
                {"glossary": "alpha", "canPropose": false, "canApprove": false},
                {"glossary": "example", "canPropose": true, "canApprove": false},
            ],
        })
    );
    let (status, _, body) = w.caller(&idp::good_token(MANAGER.0, MANAGER.1)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["glossaries"],
        json!([
            {"glossary": "alpha", "canPropose": true, "canApprove": true},
            {"glossary": "example", "canPropose": true, "canApprove": true},
        ])
    );

    // authzdesk には、使い手の鍵と Host: 127.0.0.1 を付け、Origin は付けずに、主体・関係・区分を訊く。
    let requests = w.authz.requests();
    assert_eq!(requests.len(), 2);
    let (headers, asked) = &requests[0];
    assert_eq!(headers["host"], "127.0.0.1");
    assert_eq!(
        headers["authorization"],
        format!("Bearer {}", authzdesk::KEY)
    );
    assert!(!headers.contains_key("origin"));
    let check = |relation: &str, glossary: &str| {
        json!({
            "subject": subject(EDITOR),
            "relation": relation,
            "area": format!("glossary/default/{glossary}"),
        })
    };
    assert_eq!(
        asked["checks"],
        json!([
            check("can_edit", "alpha"),
            check("can_manage", "alpha"),
            check("can_edit", "example"),
            check("can_manage", "example"),
        ])
    );

    // 公開鍵は覚える（2 度の確かめで、IdP に行くのは discovery と JWKS の 1 度ずつ）。
    assert_eq!(w.idp.discovery_fetches(), 1);
    assert_eq!(w.idp.jwks_fetches(), 1);

    // 受ける app client の 2 つ目の token も通る。scheme は大文字と小文字を問わない。
    let mut claims = idp::access_claims(EDITOR.0, EDITOR.1);
    claims["client_id"] = json!(idp::SECOND_CLIENT_ID);
    let response = w
        .caller_with(Some(&format!("bearer {}", idp::token(&claims))))
        .await;
    let (status, _, body) = read(response).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["username"], EDITOR.1);

    // 利用者の名の無い token は受けない（自分の提案を承認できない決まりが、名に依るため）。
    claims.as_object_mut().unwrap().remove("username");
    let response = w
        .caller_with(Some(&format!("bearer {}", idp::token(&claims))))
        .await;
    let (status, kind, body) = read(response).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    assert_eq!(kind.as_deref(), Some("Unauthorized"));
}

#[tokio::test]
async fn 承認の時に訊く関係は設定で替わる() {
    let idp = idp::start().await;
    let authz = authzdesk::start().await;
    let mut settings = settings(&idp, &authz.origin);
    settings.approve_relation = "can_view".to_owned();
    settings.tenant = "glossary/team-a".to_owned();
    let app =
        App::with_gate(Gate::open(&settings, authzdesk::KEY, TIMEOUT).expect("門を作る")).await;
    import(&app.db, "example", "example", "", b"[]")
        .await
        .expect("取り込む");
    authz.grant(&subject(EDITOR), "can_view", "glossary/team-a/example");
    let w = World { app, idp, authz };
    let (status, _, body) = w.caller(&idp::good_token(EDITOR.0, EDITOR.1)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["glossaries"],
        json!([{"glossary": "example", "canPropose": false, "canApprove": true}])
    );
}

#[tokio::test]
async fn 受けられない_token_は_401_で断り_authzdesk_に訊かない() {
    let w = world().await;
    let good = || idp::access_claims(EDITOR.0, EDITOR.1);
    let with = |name: &str, value: Value| {
        let mut claims = good();
        claims[name] = value;
        claims
    };
    let without = |name: &str| {
        let mut claims = good();
        claims.as_object_mut().unwrap().remove(name);
        claims
    };
    let rs256 = json!({"alg": "RS256", "kid": "k0", "typ": "JWT"});
    let cases: Vec<(&str, String)> = vec![
        (
            "期限切れ",
            idp::token(&with("exp", json!(idp::now() - 3600))),
        ),
        ("期限が無い", idp::token(&without("exp"))),
        (
            "別の発行元",
            idp::token(&with("iss", json!("http://other.example/pool"))),
        ),
        (
            "受けない app client",
            idp::token(&with("client_id", json!("someone-else"))),
        ),
        (
            "機械の token（sub が client）",
            idp::token(&with("sub", json!(idp::CLIENT_ID))),
        ),
        ("ID token", idp::token(&with("token_use", json!("id")))),
        (
            "まだ効かない",
            idp::token(&with("nbf", json!(idp::now() + 3600))),
        ),
        (
            "先の時刻に出した",
            idp::token(&with("iat", json!(idp::now() + 3600))),
        ),
        ("sub が無い", idp::token(&without("sub"))),
        ("sub の形が違う", idp::token(&with("sub", json!("a/b")))),
        ("署名が無い（alg none）", idp::unsigned(&good(), "k0")),
        (
            "HS256（alg の取り違え）",
            idp::hs256(&good(), "k0", &idp::KEYS[0]),
        ),
        ("別の鍵の署名", idp::sign(&rs256, &good(), &idp::KEYS[1])),
        (
            "知らない kid",
            idp::sign(
                &json!({"alg": "RS256", "kid": "k9"}),
                &good(),
                &idp::KEYS[0],
            ),
        ),
        (
            "kid が無い",
            idp::sign(&json!({"alg": "RS256"}), &good(), &idp::KEYS[0]),
        ),
        ("token の形でない", "not-a-token".to_owned()),
        ("中身を書き替えた", {
            let token = idp::good_token(EDITOR.0, EDITOR.1);
            let parts: Vec<&str> = token.split('.').collect();
            let forged = idp::token(&with("sub", json!(MANAGER.0)));
            let body = forged.split('.').nth(1).unwrap().to_owned();
            format!("{}.{}.{}", parts[0], body, parts[2])
        }),
    ];
    for (name, token) in &cases {
        let (status, kind, body) = w.caller(token).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{name}: {body}");
        assert_eq!(kind.as_deref(), Some("Unauthorized"), "{name}");
        assert!(body["message"].is_string(), "{name}: {body}");
    }
    // Authorization が無い・Bearer でない・token が空。401 には WWW-Authenticate: Bearer が付く。
    for authorization in [
        None,
        Some("Basic dXNlcjpwYXNz"),
        Some("Bearer "),
        Some("Bearer a b"),
    ] {
        let response = w.caller_with(authorization).await;
        assert_eq!(response.headers()["www-authenticate"], "Bearer");
        let (status, kind, _) = read(response).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{authorization:?}");
        assert_eq!(kind.as_deref(), Some("Unauthorized"));
    }
    // 断った要求では、authzdesk に 1 度も訊いていない。
    assert!(w.authz.requests().is_empty());
    // 期限は、時計のずれの許し（60 秒）の内なら通る。
    let (status, _, _) = w
        .caller(&idp::token(&with("exp", json!(idp::now() - 30))))
        .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn 鍵が替わったら_jwks_を_1_度だけ取り直す() {
    let w = world().await;
    let good = idp::access_claims(EDITOR.0, EDITOR.1);
    let k1 = idp::sign(&json!({"alg": "RS256", "kid": "k1"}), &good, &idp::KEYS[1]);
    // まだ出ていない鍵: 取り直しても無いので 401。
    assert_eq!(w.caller(&k1).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(w.idp.jwks_fetches(), 2);
    // 鍵が出た後も、間合い（60 秒）の内は取り直さない（知らない kid の token を投げ続けても、IdP を叩かない）。
    w.idp.publish("k1", 1);
    assert_eq!(w.caller(&k1).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(w.idp.jwks_fetches(), 2);
    // 前からの鍵の token は通り続ける。
    assert_eq!(
        w.caller(&idp::good_token(EDITOR.0, EDITOR.1)).await.0,
        StatusCode::OK
    );

    // 新しい server は、初めに読んだ JWKS に在る鍵 1 の token を通す。
    let w2 = world().await;
    w2.idp.publish("k1", 1);
    assert_eq!(w2.caller(&k1).await.0, StatusCode::OK);
    assert_eq!(w2.idp.jwks_fetches(), 1);
}

#[tokio::test]
async fn authzdesk_が判定できない時は_503_で断る() {
    let w = world().await;
    let token = idp::good_token(MANAGER.0, MANAGER.1);
    for mode in [
        Mode::Status(503),
        Mode::Status(500),
        // 鍵が違う・Host で断られた（設定の誤り）も、許す側に倒さない。
        Mode::Status(401),
        Mode::Status(403),
        Mode::Slow(TIMEOUT * 3),
        Mode::Garbage,
        Mode::ItemError,
        Mode::Short,
    ] {
        w.authz.set(mode.clone());
        let (status, kind, body) = w.caller(&token).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{mode:?}: {body}");
        assert_eq!(kind.as_deref(), Some("Unavailable"), "{mode:?}");
        assert_eq!(
            body["message"], "権限を判定できません（authzdesk が答えません）",
            "{mode:?}"
        );
    }
    // 送り直しはしない（問い 1 つにつき、要求は 1 つ）。
    assert_eq!(w.authz.requests().len(), 8);
    // 戻れば、そのまま通る。
    w.authz.set(Mode::Normal);
    assert_eq!(w.caller(&token).await.0, StatusCode::OK);
}

#[tokio::test]
async fn authzdesk_に届かない時と_鍵が違う時は_503_で断る() {
    let idp = idp::start().await;
    // 待ち受けていない口（取ってすぐ閉じた port）。
    let closed = {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    let gate = Gate::open(&settings(&idp, &closed), authzdesk::KEY, TIMEOUT).expect("門を作る");
    let app = App::with_gate(gate).await;
    import(&app.db, "example", "example", "", b"[]")
        .await
        .expect("取り込む");
    let authz = authzdesk::start().await;
    let w = World { app, idp, authz };
    let (status, kind, _) = w.caller(&idp::good_token(EDITOR.0, EDITOR.1)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(kind.as_deref(), Some("Unavailable"));

    // 鍵が違う（偽の authzdesk が 401 を返す）。
    let idp = idp::start().await;
    let authz = authzdesk::start().await;
    let gate = Gate::open(&settings(&idp, &authz.origin), "wrong-key", TIMEOUT).expect("門を作る");
    let app = App::with_gate(gate).await;
    // 用語集が無い間は、訊く事が無いので authzdesk に行かない（主体だけを返す）。
    let w = World { app, idp, authz };
    let (status, _, body) = w.caller(&idp::good_token(EDITOR.0, EDITOR.1)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["glossaries"], json!([]));
    assert!(w.authz.requests().is_empty());
    let World { app, idp, authz } = w;
    import(&app.db, "example", "example", "", b"[]")
        .await
        .expect("取り込む");
    let w = World { app, idp, authz };
    let (status, _, _) = w.caller(&idp::good_token(EDITOR.0, EDITOR.1)).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(w.authz.requests().len(), 1);
}

#[tokio::test]
async fn idp_に届かない時は_503_で断り_覚えた鍵が在れば確かめ続ける() {
    let w = world().await;
    let token = idp::good_token(EDITOR.0, EDITOR.1);
    // 起こした直後（公開鍵をまだ読んでいない）に IdP が壊れている: 確かめられないので 503。authzdesk には訊かない。
    w.idp.set_broken(true);
    let (status, kind, body) = w.caller(&token).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(kind.as_deref(), Some("Unavailable"));
    assert_eq!(
        body["message"],
        "token を確かめられません（IdP に届きません）"
    );
    assert!(w.authz.requests().is_empty());
    // IdP が戻れば、server を起こし直さずに通る。
    w.idp.set_broken(false);
    assert_eq!(w.caller(&token).await.0, StatusCode::OK);
    // 公開鍵を覚えた後は、IdP が壊れても、出ている token を確かめ続ける。
    w.idp.set_broken(true);
    assert_eq!(w.caller(&token).await.0, StatusCode::OK);
}

#[tokio::test]
async fn 読む操作は_token_も_idp_も_authzdesk_も要らない() {
    let w = world().await;
    w.idp.set_broken(true);
    w.authz.set(Mode::Status(503));
    let (status, _, body) = w.app.get("/api/glossaries").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["glossaries"].as_array().unwrap().len(), 2);
    // 受けられない token が付いていても、読む操作は答える（token を見ない）。
    let request = Request::builder()
        .uri("/api/glossaries/example")
        .header("host", "127.0.0.1:8815")
        .header("authorization", "Bearer not-a-token")
        .body(Body::empty())
        .unwrap();
    assert_eq!(w.app.answer(request).await.status(), StatusCode::OK);
    assert_eq!(w.idp.discovery_fetches(), 0);
    assert!(w.authz.requests().is_empty());
}

#[tokio::test]
async fn 書く口の設定の無い_server_は_503_で断る() {
    let app = App::new().await;
    for authorization in [None, Some("Bearer x.y.z")] {
        let mut request = Request::builder()
            .uri("/api/caller")
            .header("host", "127.0.0.1:8815");
        if let Some(value) = authorization {
            request = request.header("authorization", value);
        }
        let (status, kind, body) =
            read(app.answer(request.body(Body::empty()).unwrap()).await).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
        assert_eq!(kind.as_deref(), Some("Unavailable"));
    }
    // 読む操作は答える。
    assert_eq!(app.get("/api/glossaries").await.0, StatusCode::OK);
}
