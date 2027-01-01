//! 提案と決め: 提案を出す・取り下げる・承認する・却下する、用語集を作る。偽の IdP と偽の authzdesk を相手にする。
mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use common::authzdesk::{self, FakeAuthzdesk, Mode};
use common::idp::{self, FakeIdp};
use common::{App, read};
use glossary_server::config::AccessSettings;
use glossary_server::gate::Gate;
use glossary_server::import::import;
use serde_json::{Value, json};

/// 作り物の人（sub と名）。
type Person = (&'static str, &'static str);
/// 編集者（`example` に提案できる）。
const EDITOR: Person = ("00000000-0000-4000-8000-000000000001", "editor");
/// 管理者（`example` に提案も承認もできる）。
const MANAGER: Person = ("00000000-0000-4000-8000-000000000002", "manager");
/// もう 1 人の編集者（共用の書く利用者）。
const WRITER: Person = ("00000000-0000-4000-8000-000000000003", "glossary-writer");
/// もう 1 人の管理者。
const SECOND_MANAGER: Person = ("00000000-0000-4000-8000-000000000004", "second-manager");
/// 何の権限も無い人。
const OUTSIDER: Person = ("00000000-0000-4000-8000-000000000005", "outsider");

/// IdP・authzdesk への 1 度の問いの上限（試験では短くする）。
const TIMEOUT: Duration = Duration::from_millis(400);

/// 材料の用語集 `example` の用語。
const EXAMPLE: &str = r#"[
    {"fullyQualifiedName": "example.sample-term", "name": "sample-term", "displayName": "見本の用語",
     "status": "Approved", "version": "0.3", "synonyms": ["見本"], "description": "作り物の用語。"},
    {"fullyQualifiedName": "example.alpha-term", "name": "alpha-term", "displayName": "初めの用語",
     "status": "Approved", "version": "1.0", "synonyms": [], "description": "もう 1 つの作り物の用語。"}
]"#;

type Answer = (StatusCode, Option<String>, Value);

struct World {
    app: App,
    // 落とすと止まるので、握っておく。
    _idp: FakeIdp,
    authz: FakeAuthzdesk,
}

fn subject(person: Person) -> String {
    format!("user:idp/{}", person.0)
}

/// 偽の IdP・偽の authzdesk と、用語集 `example`（用語 2 つ）を持つ server。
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
    let gate = Gate::open(&settings, authzdesk::KEY, TIMEOUT).expect("門を作る");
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
    let area = "glossary/default/example";
    for person in [EDITOR, WRITER, MANAGER, SECOND_MANAGER] {
        authz.grant(&subject(person), "can_edit", area);
    }
    for person in [MANAGER, SECOND_MANAGER] {
        authz.grant(&subject(person), "can_manage", area);
    }
    World {
        app,
        _idp: idp,
        authz,
    }
}

impl World {
    /// 要求を送る。`who` が在れば、その人の token を付ける。
    async fn call(
        &self,
        method: Method,
        uri: &str,
        who: Option<Person>,
        body: Option<Value>,
    ) -> Answer {
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1:8815");
        if let Some((sub, username)) = who {
            request = request.header(
                "authorization",
                format!("Bearer {}", idp::good_token(sub, username)),
            );
        }
        let body = match body {
            Some(value) => {
                request = request.header("content-type", "application/json");
                Body::from(value.to_string())
            }
            None => Body::empty(),
        };
        read(
            self.app
                .answer(request.body(body).expect("要求を作る"))
                .await,
        )
        .await
    }

    async fn get(&self, uri: &str) -> Answer {
        self.call(Method::GET, uri, None, None).await
    }

    async fn put(&self, who: Person, id: &str, body: Value) -> Answer {
        self.call(
            Method::PUT,
            &format!("/api/proposals/{id}"),
            Some(who),
            Some(body),
        )
        .await
    }

    /// 決めを付ける（`action` は `approve`・`reject`・`withdraw`）。
    async fn decide(&self, who: Person, id: &str, action: &str) -> Answer {
        self.call(
            Method::POST,
            &format!("/api/proposals/{id}/{action}"),
            Some(who),
            Some(json!({})),
        )
        .await
    }

    /// 出して、別の管理者が承認する。
    async fn put_and_approve(&self, id: &str, body: Value) -> Value {
        let (status, _, answer) = self.put(EDITOR, id, body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        let (status, _, answer) = self.decide(MANAGER, id, "approve").await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer["proposal"].clone()
    }

    async fn term(&self, name: &str) -> Answer {
        self.get(&format!("/api/glossaries/example/terms/{name}"))
            .await
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.app.db.read())
            .await
            .expect("数える")
    }

    /// 表の行の数（何も書かれていない事を見る）。
    async fn rows(&self) -> (i64, i64, i64, i64) {
        (
            self.count("select count(*) from proposals").await,
            self.count("select count(*) from decisions").await,
            self.count("select count(*) from term_revisions").await,
            self.count("select count(*) from glossary_revisions").await,
        )
    }

    /// 用語集を作る。
    async fn create(&self, who: Person, name: &str, description: &str) -> Answer {
        self.call(
            Method::PUT,
            &format!("/api/glossaries/{name}"),
            Some(who),
            Some(json!({"displayName": "新しい用語集", "description": description})),
        )
        .await
    }
}

/// `example.sample-term` を直す提案（もとは取り込んだ 0.3）。
fn update(description: &str) -> Value {
    json!({
        "glossary": "example",
        "kind": "term_update",
        "term": "sample-term",
        "baseVersion": "0.3",
        "displayName": "見本の用語",
        "description": description,
        "synonyms": ["見本", "サンプル"],
        "reason": "説明を直す",
    })
}

#[tokio::test]
async fn 直す提案は_承認まで読む口の文を替えない() {
    let w = world().await;
    let (status, _, body) = w.put(EDITOR, "proposal-0001", update("直した説明。")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let proposal = &body["proposal"];
    assert_eq!(proposal["id"], "proposal-0001");
    assert_eq!(proposal["status"], "pending");
    assert_eq!(proposal["kind"], "term_update");
    assert_eq!(proposal["baseVersion"], "0.3");
    assert_eq!(
        proposal["proposer"],
        json!({"subject": subject(EDITOR), "username": "editor", "issuer": idp::ISSUER})
    );
    assert!(proposal.get("decision").is_none(), "{proposal}");
    // 編集の権限だけの者には、知らせは無い。
    assert!(body.get("notice").is_none(), "{body}");

    // 提案だけでは、読む口は替わらない。
    let (_, _, term) = w.term("sample-term").await;
    assert_eq!(term["term"]["version"], "0.3");
    assert_eq!(term["term"]["description"], "作り物の用語。");

    // 読むのに token は要らない。
    let (status, _, got) = w.get("/api/proposals/proposal-0001").await;
    assert_eq!(status, StatusCode::OK, "{got}");
    assert_eq!(&got["proposal"], proposal);

    let (status, _, body) = w.decide(MANAGER, "proposal-0001", "approve").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let proposal = &body["proposal"];
    assert_eq!(proposal["status"], "approved");
    assert_eq!(proposal["decision"]["outcome"], "approved");
    assert_eq!(proposal["decision"]["resultVersion"], "0.4");
    assert_eq!(
        proposal["decision"]["decider"],
        json!({"subject": subject(MANAGER), "username": "manager", "issuer": idp::ISSUER})
    );

    // 承認で、バージョンが 0.1 上がり、文が替わる。
    let (_, _, term) = w.term("sample-term").await;
    assert_eq!(term["term"]["version"], "0.4");
    assert_eq!(term["term"]["description"], "直した説明。");
    assert_eq!(term["term"]["synonyms"], json!(["見本", "サンプル"]));
    let (_, _, revisions) = w
        .get("/api/glossaries/example/terms/sample-term/revisions")
        .await;
    let revisions = revisions["revisions"].as_array().expect("バージョンの並び");
    assert_eq!(revisions.len(), 2);
    assert_eq!(revisions[0]["version"], "0.4");
    assert_eq!(revisions[0]["source"], "proposal");
    assert_eq!(revisions[1]["version"], "0.3");
    assert_eq!(revisions[1]["description"], "作り物の用語。");
}

#[tokio::test]
async fn 作る_消す_戻す提案も_承認まで読む口を替えない() {
    let w = world().await;
    // 作る。
    let create = json!({
        "glossary": "example", "kind": "term_create", "term": "new-term",
        "displayName": "新しい用語", "description": "作った用語。", "reason": "足す",
    });
    let (status, _, body) = w.put(EDITOR, "proposal-create", create).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // 別名を書かなければ、空の並び。
    assert_eq!(body["proposal"]["synonyms"], json!([]));
    assert_eq!(w.term("new-term").await.0, StatusCode::NOT_FOUND);
    let (status, _, body) = w.decide(MANAGER, "proposal-create", "approve").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["proposal"]["decision"]["resultVersion"], "0.1");
    let (status, _, term) = w.term("new-term").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(term["term"]["version"], "0.1");
    assert_eq!(term["term"]["displayName"], "新しい用語");

    // 消す。
    let delete = json!({
        "glossary": "example", "kind": "term_delete", "term": "new-term",
        "baseVersion": "0.1", "reason": "要らなくなった",
    });
    let (status, _, body) = w.put(EDITOR, "proposal-delete", delete).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(w.term("new-term").await.0, StatusCode::OK);
    let (status, _, body) = w.decide(MANAGER, "proposal-delete", "approve").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["proposal"]["decision"]["resultVersion"], "0.2");
    assert_eq!(w.term("new-term").await.0, StatusCode::NOT_FOUND);
    let (_, _, found) = w.get("/api/terms?q=new-term").await;
    assert_eq!(found["terms"], json!([]));
    let (_, _, revisions) = w
        .get("/api/glossaries/example/terms/new-term/revisions")
        .await;
    assert_eq!(revisions["revisions"][0]["version"], "0.2");
    assert_eq!(revisions["revisions"][0]["deleted"], true);

    // 消した用語は、作る提案でなく、戻す提案で戻す。
    let again = json!({
        "glossary": "example", "kind": "term_create", "term": "new-term",
        "displayName": "新しい用語", "description": "作り直した用語。", "reason": "足す",
    });
    let (status, kind, body) = w.put(EDITOR, "proposal-again", again).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(kind.as_deref(), Some("Conflict"));
    assert!(
        body["message"].as_str().unwrap().contains("term_restore"),
        "{body}"
    );

    // 戻す（消す前の文で戻る）。
    let restore = json!({
        "glossary": "example", "kind": "term_restore", "term": "new-term",
        "baseVersion": "0.2", "reason": "やはり要る",
    });
    let (status, _, body) = w.put(EDITOR, "proposal-restore", restore).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(w.term("new-term").await.0, StatusCode::NOT_FOUND);
    let (status, _, body) = w.decide(MANAGER, "proposal-restore", "approve").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, term) = w.term("new-term").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(term["term"]["version"], "0.3");
    assert_eq!(term["term"]["description"], "作った用語。");
}

#[tokio::test]
async fn 用語集の表示名と説明も_提案と承認で替わる() {
    let w = world().await;
    let body = json!({
        "glossary": "example", "kind": "glossary_update", "baseRevision": 1,
        "displayName": "見本の用語集（改）", "description": "直した説明。", "reason": "名を直す",
    });
    let (status, _, answer) = w.put(EDITOR, "proposal-glossary", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["proposal"]["baseRevision"], 1);
    assert!(answer["proposal"].get("term").is_none());
    let (_, _, glossary) = w.get("/api/glossaries/example").await;
    assert_eq!(glossary["glossary"]["displayName"], "見本の用語集");
    assert_eq!(glossary["glossary"]["revision"], 1);

    let (status, _, answer) = w.decide(MANAGER, "proposal-glossary", "approve").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["proposal"]["decision"]["resultRevision"], 2);
    assert!(
        answer["proposal"]["decision"]
            .get("resultVersion")
            .is_none()
    );
    let (_, _, glossary) = w.get("/api/glossaries/example").await;
    assert_eq!(glossary["glossary"]["displayName"], "見本の用語集（改）");
    assert_eq!(glossary["glossary"]["description"], "直した説明。");
    assert_eq!(glossary["glossary"]["revision"], 2);
    let (_, _, revisions) = w.get("/api/glossaries/example/revisions").await;
    assert_eq!(revisions["revisions"][0]["source"], "proposal");

    // もとにしたバージョンが古い提案は、出せない。
    let (status, _, answer) = w.put(EDITOR, "proposal-glossary-2", body).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
}

#[tokio::test]
async fn 自分の出した提案は承認できない() {
    let w = world().await;
    let (status, _, body) = w
        .put(MANAGER, "proposal-0001", update("直した説明。"))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // 承認もできる者が出すと、知らせが付く。
    assert!(
        body["notice"].as_str().is_some_and(|n| n.contains("承認")),
        "{body}"
    );

    let before = w.rows().await;
    let (status, kind, body) = w.decide(MANAGER, "proposal-0001", "approve").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(kind.as_deref(), Some("Forbidden"));
    assert!(body["message"].as_str().unwrap().contains("自分"), "{body}");

    // IdP を作り直した後のように、id（sub）が替わっても、利用者の名が同じなら断る（大文字と小文字も分けない）。
    for (reborn, name) in [
        ("00000000-0000-4000-8000-0000000000aa", "manager"),
        ("00000000-0000-4000-8000-0000000000ab", "Manager"),
    ] {
        w.authz.grant(
            &format!("user:idp/{reborn}"),
            "can_manage",
            "glossary/default/example",
        );
        let (status, _, body) = w.decide((reborn, name), "proposal-0001", "approve").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{name}: {body}");
    }
    assert_eq!(w.rows().await, before);
    assert_eq!(w.term("sample-term").await.2["term"]["version"], "0.3");

    // 別の管理者は承認できる。
    let (status, _, body) = w.decide(SECOND_MANAGER, "proposal-0001", "approve").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(w.term("sample-term").await.2["term"]["version"], "0.4");
}

#[tokio::test]
async fn 編集の権限だけの者は_承認も却下もできない() {
    let w = world().await;
    let (status, _, body) = w.put(EDITOR, "proposal-0001", update("直した説明。")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let before = w.rows().await;
    for action in ["approve", "reject"] {
        for who in [WRITER, EDITOR, OUTSIDER] {
            let (status, kind, body) = w.decide(who, "proposal-0001", action).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{action} {who:?}: {body}");
            assert_eq!(kind.as_deref(), Some("Forbidden"));
        }
    }
    // 権限の無い者は、提案も出せない。
    let (status, _, body) = w.put(OUTSIDER, "proposal-0002", update("別の説明。")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(w.rows().await, before);
    assert_eq!(w.term("sample-term").await.2["term"]["version"], "0.3");
}

#[tokio::test]
async fn token_が無ければ_書く操作は_401() {
    let w = world().await;
    let before = w.rows().await;
    let cases = [
        (
            Method::PUT,
            "/api/proposals/proposal-0001",
            update("直した説明。"),
        ),
        (
            Method::POST,
            "/api/proposals/proposal-0001/approve",
            json!({}),
        ),
        (
            Method::POST,
            "/api/proposals/proposal-0001/reject",
            json!({}),
        ),
        (
            Method::POST,
            "/api/proposals/proposal-0001/withdraw",
            json!({}),
        ),
        (
            Method::PUT,
            "/api/glossaries/new-glossary",
            json!({"displayName": "新しい用語集", "description": ""}),
        ),
    ];
    for (method, uri, body) in cases {
        let (status, kind, body) = w.call(method, uri, None, Some(body)).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}: {body}");
        assert_eq!(kind.as_deref(), Some("Unauthorized"));
    }
    assert_eq!(w.rows().await, before);
    assert!(w.authz.requests().is_empty());
}

#[tokio::test]
async fn もとにしたバージョンが替わった提案は_承認できない() {
    let w = world().await;
    for (id, text) in [
        ("proposal-0001", "1 つ目の直し。"),
        ("proposal-0002", "2 つ目の直し。"),
    ] {
        let (status, _, body) = w.put(EDITOR, id, update(text)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (status, _, body) = w.decide(MANAGER, "proposal-0001", "approve").await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let before = w.rows().await;
    let (status, kind, body) = w.decide(MANAGER, "proposal-0002", "approve").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(kind.as_deref(), Some("Conflict"));
    assert!(body["message"].as_str().unwrap().contains("0.4"), "{body}");
    assert_eq!(w.rows().await, before);
    let (_, _, term) = w.term("sample-term").await;
    assert_eq!(term["term"]["description"], "1 つ目の直し。");
    // 承認できなかった提案は、承認待ちのまま（却下か取り下げで閉じる）。
    assert_eq!(
        w.get("/api/proposals/proposal-0002").await.2["proposal"]["status"],
        "pending"
    );

    // 古いバージョンをもとにした提案は、出す時にも断る。
    let (status, _, body) = w
        .put(EDITOR, "proposal-0003", update("3 つ目の直し。"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    // 今の文と同じ提案も断る。
    let mut same = update("1 つ目の直し。");
    same["baseVersion"] = json!("0.4");
    let (status, _, body) = w.put(EDITOR, "proposal-0004", same).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    let (status, _, body) = w.decide(MANAGER, "proposal-0002", "reject").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["proposal"]["status"], "rejected");
    assert!(body["proposal"]["decision"].get("resultVersion").is_none());
}

#[tokio::test]
async fn 同じ要求の送り直しで_2_重に書かれない() {
    let w = world().await;
    let (status, _, first) = w.put(EDITOR, "proposal-0001", update("直した説明。")).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let rows = w.rows().await;
    let (status, _, again) = w.put(EDITOR, "proposal-0001", update("直した説明。")).await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again, first);
    assert_eq!(w.rows().await, rows);

    // 同じ id の別の中身・別の者の提案は断る。
    let (status, _, body) = w.put(EDITOR, "proposal-0001", update("別の説明。")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, _, body) = w.put(WRITER, "proposal-0001", update("直した説明。")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(w.rows().await, rows);

    // 承認の送り直しも、バージョンを 1 つしか足さない。
    let (status, _, first) = w.decide(MANAGER, "proposal-0001", "approve").await;
    assert_eq!(status, StatusCode::OK, "{first}");
    let rows = w.rows().await;
    let (status, _, again) = w.decide(MANAGER, "proposal-0001", "approve").await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again, first);
    assert_eq!(w.rows().await, rows);
    assert_eq!(w.term("sample-term").await.2["term"]["version"], "0.4");

    // 決めは提案 1 つに 1 つ。別の者の承認・別の決めは断る。
    for (who, action) in [
        (SECOND_MANAGER, "approve"),
        (MANAGER, "reject"),
        (EDITOR, "withdraw"),
    ] {
        let (status, kind, body) = w.decide(who, "proposal-0001", action).await;
        assert_eq!(status, StatusCode::CONFLICT, "{action}: {body}");
        assert_eq!(kind.as_deref(), Some("Conflict"));
    }
    assert_eq!(w.rows().await, rows);

    // 決めの済んだ提案の送り直しも、初めの提案（決めつき）を返す。
    let (status, _, body) = w.put(EDITOR, "proposal-0001", update("直した説明。")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["proposal"]["status"], "approved");
}

#[tokio::test]
async fn 取り下げられるのは_出した者だけ() {
    let w = world().await;
    let mut body = update("直した説明。");
    body["note"] = json!("session example-1");
    let (status, _, answer) = w.put(WRITER, "proposal-0001", body).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["proposal"]["note"], "session example-1");

    // 同じ名でも、主体の違う者（IdP を作り直した後に、同じ名で作られた別の人）は取り下げられない。
    let namesake: Person = ("00000000-0000-4000-8000-000000000009", WRITER.1);
    w.authz
        .grant(&subject(namesake), "can_edit", "glossary/default/example");
    for who in [EDITOR, MANAGER, OUTSIDER, namesake] {
        let (status, _, body) = w.decide(who, "proposal-0001", "withdraw").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{who:?}: {body}");
    }
    let (status, _, body) = w
        .call(
            Method::POST,
            "/api/proposals/proposal-0001/withdraw",
            Some(WRITER),
            Some(json!({"comment": "出し直す"})),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["proposal"]["status"], "withdrawn");
    assert_eq!(body["proposal"]["decision"]["comment"], "出し直す");
    // 送り直しは、同じ結果。
    let (status, _, again) = w.decide(WRITER, "proposal-0001", "withdraw").await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again, body);
    // 取り下げた提案は、承認できない。
    let (status, _, body) = w.decide(MANAGER, "proposal-0001", "approve").await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(w.term("sample-term").await.2["term"]["version"], "0.3");
}

#[tokio::test]
async fn 種類に合わない欄と_無い物は断る() {
    let w = world().await;
    let before = w.rows().await;
    let without = |name: &str| {
        let mut body = update("直した説明。");
        body.as_object_mut().unwrap().remove(name);
        body
    };
    let with = |name: &str, value: Value| {
        let mut body = update("直した説明。");
        body[name] = value;
        body
    };
    let cases = [
        ("もとにしたバージョンが無い", without("baseVersion")),
        ("別名が無い", without("synonyms")),
        ("用語の名が無い", without("term")),
        ("訳が無い", without("reason")),
        ("用語集のバージョンを書いた", with("baseRevision", json!(1))),
        ("読めないバージョン", with("baseVersion", json!("0.03"))),
        ("知らない種類", with("kind", json!("term_rename"))),
        (
            "長すぎる表示名",
            with("displayName", json!("あ".repeat(201))),
        ),
        (
            "消す提案に文を書いた",
            json!({"glossary": "example", "kind": "term_delete", "term": "sample-term",
                   "baseVersion": "0.3", "description": "x", "reason": "消す"}),
        ),
        (
            "用語集の提案に用語の名を書いた",
            json!({"glossary": "example", "kind": "glossary_update", "term": "sample-term",
                   "baseRevision": 1, "displayName": "x", "description": "y", "reason": "直す"}),
        ),
    ];
    for (what, body) in cases {
        let (status, kind, answer) = w.put(EDITOR, "proposal-0001", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{what}: {answer}");
        assert_eq!(kind.as_deref(), Some("ValidationException"), "{what}");
    }
    // id の形。
    let (status, _, _) = w.put(EDITOR, "short", update("直した説明。")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // 無い用語集・無い用語・消えていない用語を戻す。
    let mut missing = update("直した説明。");
    missing["glossary"] = json!("missing");
    let (status, kind, body) = w.put(EDITOR, "proposal-0001", missing).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(kind.as_deref(), Some("NotFound"));
    let mut no_term = update("直した説明。");
    no_term["term"] = json!("missing-term");
    let (status, _, body) = w.put(EDITOR, "proposal-0001", no_term).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let restore = json!({"glossary": "example", "kind": "term_restore", "term": "sample-term",
                         "baseVersion": "0.3", "reason": "戻す"});
    let (status, _, body) = w.put(EDITOR, "proposal-0001", restore).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let exists = json!({"glossary": "example", "kind": "term_create", "term": "sample-term",
                        "displayName": "x", "description": "y", "reason": "足す"});
    let (status, _, body) = w.put(EDITOR, "proposal-0001", exists).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // 無い提案。
    for action in ["approve", "reject", "withdraw"] {
        let (status, kind, body) = w.decide(MANAGER, "proposal-9999", action).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{action}: {body}");
        assert_eq!(kind.as_deref(), Some("NotFound"));
    }
    assert_eq!(
        w.get("/api/proposals/proposal-9999").await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(w.rows().await, before);
}

#[tokio::test]
async fn authzdesk_が判定できない時は_何も書かずに_503() {
    let w = world().await;
    let (status, _, body) = w.put(EDITOR, "proposal-0001", update("直した説明。")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let before = w.rows().await;
    for mode in [
        Mode::Status(503),
        Mode::Status(403),
        Mode::Slow(TIMEOUT * 3),
        Mode::Garbage,
        Mode::ItemError,
    ] {
        w.authz.set(mode);
        let answers = [
            w.put(EDITOR, "proposal-0002", update("別の説明。")).await,
            w.decide(MANAGER, "proposal-0001", "approve").await,
            w.decide(MANAGER, "proposal-0001", "reject").await,
            w.decide(EDITOR, "proposal-0001", "withdraw").await,
            w.create(MANAGER, "new-glossary", "").await,
        ];
        for (status, kind, body) in answers {
            assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
            assert_eq!(kind.as_deref(), Some("Unavailable"));
        }
    }
    assert_eq!(w.rows().await, before);
    assert_eq!(w.term("sample-term").await.2["term"]["version"], "0.3");
    assert_eq!(
        w.get("/api/glossaries/new-glossary").await.0,
        StatusCode::NOT_FOUND
    );
    // 読む口は、authzdesk に依らない。
    assert_eq!(w.get("/api/proposals").await.0, StatusCode::OK);

    // 戻れば、同じ要求がそのまま通る。
    w.authz.set(Mode::Normal);
    let (status, _, body) = w.decide(MANAGER, "proposal-0001", "approve").await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn 提案の一覧は_新しい順で_絞れて_ページで送れる() {
    let w = world().await;
    let other = json!({
        "glossary": "example", "kind": "term_update", "term": "alpha-term", "baseVersion": "1.0",
        "displayName": "初めの用語", "description": "直した説明。", "synonyms": [], "reason": "直す",
    });
    for (id, body) in [
        ("proposal-0001", update("1 つ目。")),
        ("proposal-0002", update("2 つ目。")),
        ("proposal-0003", other),
        ("proposal-0004", update("4 つ目。")),
    ] {
        let (status, _, answer) = w.put(EDITOR, id, body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        // 出した時刻（ミリ秒）が並びの鍵なので、時刻をずらす。
        tokio::time::sleep(Duration::from_millis(3)).await;
    }
    assert_eq!(
        w.decide(MANAGER, "proposal-0001", "approve").await.0,
        StatusCode::OK
    );
    assert_eq!(
        w.decide(MANAGER, "proposal-0002", "reject").await.0,
        StatusCode::OK
    );

    let ids = |answer: &Value| -> Vec<String> {
        answer["proposals"]
            .as_array()
            .expect("提案の並び")
            .iter()
            .map(|p| p["id"].as_str().expect("id").to_owned())
            .collect()
    };
    let (status, _, all) = w.get("/api/proposals").await;
    assert_eq!(status, StatusCode::OK, "{all}");
    assert_eq!(
        ids(&all),
        [
            "proposal-0004",
            "proposal-0003",
            "proposal-0002",
            "proposal-0001"
        ]
    );
    assert!(all.get("nextToken").is_none());

    for (query, want) in [
        ("status=pending", vec!["proposal-0004", "proposal-0003"]),
        ("status=approved", vec!["proposal-0001"]),
        ("status=rejected", vec!["proposal-0002"]),
        ("status=withdrawn", vec![]),
        ("glossary=example&term=alpha-term", vec!["proposal-0003"]),
        (
            "glossary=example&term=sample-term&status=pending",
            vec!["proposal-0004"],
        ),
        ("glossary=missing", vec![]),
    ] {
        let (status, _, answer) = w.get(&format!("/api/proposals?{query}")).await;
        assert_eq!(status, StatusCode::OK, "{query}: {answer}");
        assert_eq!(ids(&answer), want, "{query}");
    }

    // ページ送り。
    let mut seen = Vec::new();
    let mut uri = "/api/proposals?maxResults=3".to_owned();
    loop {
        let (status, _, answer) = w.get(&uri).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        seen.extend(ids(&answer));
        match answer["nextToken"].as_str() {
            Some(token) => uri = format!("/api/proposals?maxResults=3&nextToken={token}"),
            None => break,
        }
    }
    assert_eq!(seen, ids(&all));

    for bad in [
        "term=sample-term",
        "status=open",
        "nextToken=not-a-token",
        "maxResults=0",
    ] {
        let (status, _, answer) = w.get(&format!("/api/proposals?{bad}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {answer}");
    }
}

#[tokio::test]
async fn 用語集を作れるのは_区分の登録の在る名の_管理者だけ() {
    let w = world().await;
    w.authz.grant(
        &subject(MANAGER),
        "can_manage",
        "glossary/default/new-glossary",
    );
    w.authz.grant(
        &subject(EDITOR),
        "can_edit",
        "glossary/default/new-glossary",
    );
    let before = w.rows().await;
    // 編集の権限だけの者と、区分の登録の無い名は断る。
    let (status, kind, body) = w.create(EDITOR, "new-glossary", "作り物。").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(kind.as_deref(), Some("Forbidden"));
    let (status, _, body) = w.create(MANAGER, "unregistered", "作り物。").await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(w.rows().await, before);
    assert_eq!(
        w.get("/api/glossaries/new-glossary").await.0,
        StatusCode::NOT_FOUND
    );

    let (status, _, body) = w.create(MANAGER, "new-glossary", "作り物。").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["glossary"]["name"], "new-glossary");
    assert_eq!(body["glossary"]["revision"], 1);
    let (status, _, got) = w.get("/api/glossaries/new-glossary").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(got["glossary"], body["glossary"]);
    let (_, _, revisions) = w.get("/api/glossaries/new-glossary/revisions").await;
    assert_eq!(revisions["revisions"][0]["source"], "create");

    // 送り直しは同じ結果。別の中身・別の者・もう在る名は断る。
    let rows = w.rows().await;
    let (status, _, again) = w.create(MANAGER, "new-glossary", "作り物。").await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_eq!(again, body);
    let (status, kind, answer) = w.create(MANAGER, "new-glossary", "別の説明。").await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(kind.as_deref(), Some("Conflict"));
    w.authz.grant(
        &subject(SECOND_MANAGER),
        "can_manage",
        "glossary/default/new-glossary",
    );
    let (status, _, answer) = w.create(SECOND_MANAGER, "new-glossary", "作り物。").await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    let (status, _, answer) = w.create(MANAGER, "example", "作り物。").await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(w.rows().await, rows);

    // 作った用語集にも、提案を出して承認できる（区分の権限が在れば）。
    w.authz.grant(
        &subject(MANAGER),
        "can_edit",
        "glossary/default/new-glossary",
    );
    let term = json!({
        "glossary": "new-glossary", "kind": "term_create", "term": "sample-term",
        "displayName": "見本の用語", "description": "作り物の用語。", "reason": "足す",
    });
    let (status, _, answer) = w.put(EDITOR, "proposal-0001", term).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let (status, _, answer) = w.decide(MANAGER, "proposal-0001", "approve").await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let (status, _, got) = w
        .get("/api/glossaries/new-glossary/terms/sample-term")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(got["term"]["version"], "0.1");
}

#[tokio::test]
async fn 決めは_本文が無くても受ける() {
    let w = world().await;
    let (status, _, body) = w.put(EDITOR, "proposal-0001", update("直した説明。")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _, body) = w
        .call(
            Method::POST,
            "/api/proposals/proposal-0001/reject",
            Some(MANAGER),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["proposal"]["status"], "rejected");
    assert!(body["proposal"]["decision"].get("comment").is_none());
    // 送り直しで使う put_and_approve の形も、ここで 1 度通す。
    let proposal = w
        .put_and_approve("proposal-0002", update("直した説明。"))
        .await;
    assert_eq!(proposal["decision"]["resultVersion"], "0.4");
}

#[tokio::test]
async fn 読む人の見る字を違える字は_受けない() {
    let w = world().await;
    let before = w.rows().await;
    // 行の頭へ戻る・ANSI の並び・C1・字の向き・見えない字。1 行の欄には、行分けと tab も書けない。
    let cases: [(&str, Value, &str); 9] = [
        ("description", json!("説明。\r上書き"), "U+000D"),
        ("description", json!("\u{1b}[8m隠した字"), "U+001B"),
        ("description", json!("逆\u{202e}向き"), "U+202E"),
        ("displayName", json!("見本\nの用語"), "U+000A"),
        ("displayName", json!("見本\u{9b}2J"), "U+009B"),
        ("synonyms", json!(["見本", "別\t名"]), "U+0009"),
        ("reason", json!("訳\u{200b}"), "U+200B"),
        ("reason", json!("訳\n状態: 承認"), "U+000A"),
        ("note", json!("session\u{7f}"), "U+007F"),
    ];
    for (field, value, code) in cases {
        let mut body = update("直した説明。");
        body["note"] = json!("session example-1");
        body[field] = value;
        let (status, kind, answer) = w.put(EDITOR, "proposal-0001", body).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {answer}");
        assert_eq!(kind.as_deref(), Some("ValidationException"), "{field}");
        let message = answer["message"].as_str().unwrap();
        assert!(
            message.contains(field) && message.contains(code),
            "{message}"
        );
    }
    assert_eq!(w.rows().await, before);

    // 説明には、行分けと tab を書ける。
    let (status, _, answer) = w
        .put(EDITOR, "proposal-0001", update("1 行目。\n\t2 行目。"))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    // 決めの添え書きも同じ（断った時は、決めを付けない）。
    for action in ["approve", "reject", "withdraw"] {
        let (status, _, answer) = w
            .call(
                Method::POST,
                &format!("/api/proposals/proposal-0001/{action}"),
                Some(if action == "withdraw" {
                    EDITOR
                } else {
                    MANAGER
                }),
                Some(json!({"comment": "よい\r\u{1b}[2K却下"})),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{action}: {answer}");
        assert!(answer["message"].as_str().unwrap().contains("comment"));
    }
    let (_, _, got) = w.get("/api/proposals/proposal-0001").await;
    assert_eq!(got["proposal"]["status"], "pending");

    // 用語集を作る時の表示名と説明も同じ。
    let (status, _, answer) = w
        .call(
            Method::PUT,
            "/api/glossaries/new-glossary",
            Some(MANAGER),
            Some(json!({"displayName": "新しい\u{202e}用語集", "description": ""})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    let (status, _, answer) = w
        .call(
            Method::PUT,
            "/api/glossaries/new-glossary",
            Some(MANAGER),
            Some(json!({"displayName": "新しい用語集", "description": "説明\r"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
    assert_eq!(
        w.get("/api/glossaries/new-glossary").await.0,
        StatusCode::NOT_FOUND
    );
}
