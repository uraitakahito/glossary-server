//! 取り込みと読む操作の試験。材料は作り物の用語集 `example`（tests/data/example.json。glossary の repo の
//! `terms/<用語集>.json` と同じ形）。
// 試験の道具は、folder の中を見るのに同期の std::fs を使う（clippy.toml の断りを外す）。
#![allow(clippy::disallowed_methods)]

mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use common::App;
use glossary_server::import::{ImportError, Imported, import};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions};
use tower::ServiceExt;

const EXAMPLE: &str = include_str!("data/example.json");

fn entries() -> Vec<Value> {
    serde_json::from_str(EXAMPLE).expect("材料が JSON")
}

impl App {
    /// 材料の用語集 `example` を取り込む。
    async fn with_example() -> App {
        let app = App::new().await;
        let done = import(
            &app.db,
            "example",
            "見本の用語集",
            "作り物の用語集。",
            EXAMPLE.as_bytes(),
        )
        .await
        .expect("取り込む");
        assert_eq!(
            done,
            Imported {
                glossary: "example".to_owned(),
                terms: 3
            }
        );
        app
    }

    /// 試験が DB に直に書く接続（後の段の書く操作の代わりに、バージョンを足す）。
    async fn writer(&self) -> SqlitePool {
        SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(self.dir.0.join("glossary-server.db"))
                    .foreign_keys(true),
            )
            .await
            .expect("DB に繋ぐ")
    }

    /// 用語 `example.sample-term` に、承認された提案からできたバージョンを足す。
    async fn add_revision(&self, version: i64, description: &str, deleted: bool) {
        let pool = self.writer().await;
        let proposal = format!("proposal-{version}");
        sqlx::query(
            "insert into proposals (id, glossary, kind, term, base_version, display_name, description, synonyms, \
             reason, proposer_subject, proposer_username, proposer_issuer, created_at) \
             values (?1, 'example', 'term_update', 'sample-term', ?2, '見本の用語', ?3, '[]', '作り物の訳', \
             'user:idp/00000000-0000-4000-8000-000000000001', 'example-user', 'http://idp.example', \
             '2027-01-01T00:00:00.000Z')",
        )
        .bind(&proposal)
        .bind(version - 1)
        .bind(description)
        .execute(&pool)
        .await
        .expect("提案を足す");
        sqlx::query(
            "insert into term_revisions (glossary, name, version, display_name, description, synonyms, deleted, \
             source, proposal, decided_by, created_at) \
             values ('example', 'sample-term', ?1, '見本の用語', ?2, '[]', ?3, 'proposal', ?4, \
             'user:idp/00000000-0000-4000-8000-000000000002', '2027-01-01T00:00:01.000Z')",
        )
        .bind(version)
        .bind(description)
        .bind(deleted)
        .bind(&proposal)
        .execute(&pool)
        .await
        .expect("バージョンを足す");
        pool.close().await;
    }
}

fn names(terms: &Value) -> Vec<&str> {
    terms
        .as_array()
        .expect("並び")
        .iter()
        .map(|term| term["name"].as_str().expect("名"))
        .collect()
}

/// 段の受け入れ: 取り込んだ用語を読むと、取り込んだ file の 7 欄（バージョンの字も）がそのまま返る。
#[tokio::test]
async fn imported_terms_read_back_with_the_same_fields_and_version() {
    let app = App::with_example().await;
    for entry in entries() {
        let name = entry["name"].as_str().expect("名");
        let (status, _, body) = app
            .get(&format!("/api/glossaries/example/terms/{name}"))
            .await;
        assert_eq!(status, StatusCode::OK, "{name}");
        let term = &body["term"];
        for field in [
            "fullyQualifiedName",
            "name",
            "displayName",
            "status",
            "version",
            "synonyms",
            "description",
        ] {
            assert_eq!(term[field], entry[field], "{name} の {field}");
        }
        assert_eq!(term["glossary"], "example");
        assert!(term["updatedAt"].as_str().is_some_and(|s| s.ends_with('Z')));
    }
    // 一覧も、file と同じ並び（名の順）で、同じ 7 欄を返す。
    let (status, _, body) = app.get("/api/glossaries/example/terms").await;
    assert_eq!(status, StatusCode::OK);
    let listed = body["terms"].as_array().expect("並び");
    assert_eq!(listed.len(), 3);
    for (term, entry) in listed.iter().zip(entries()) {
        for (field, value) in entry.as_object().expect("項") {
            assert_eq!(&term[field], value, "{field}");
        }
    }
    assert!(body.get("nextToken").is_none());
}

/// 段の受け入れ: 承認されていない項が 1 つでも在れば、取り込みは止まり、何も書かない。
#[tokio::test]
async fn import_stops_on_unapproved_terms_and_writes_nothing() {
    let app = App::new().await;
    let mut terms = entries();
    terms[1]["status"] = json!("In Review");
    terms[2]["status"] = json!("Draft");
    let error = import(
        &app.db,
        "example",
        "見本の用語集",
        "",
        Value::from(terms).to_string().as_bytes(),
    )
    .await
    .expect_err("止まる");
    match &error {
        ImportError::NotApproved(lines) => assert_eq!(
            lines,
            &[
                "example.beta-term（In Review）",
                "example.sample-term（Draft）"
            ]
        ),
        other => panic!("{other}"),
    }
    let (status, _, body) = app.get("/api/glossaries").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["glossaries"], json!([]));
    let (status, kind, _) = app.get("/api/glossaries/example/terms").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(kind.as_deref(), Some("NotFound"));
}

/// 決まりに合わない file は取り込まず、合わない所を全て挙げる。同じ用語集は 2 度取り込まない。
#[tokio::test]
async fn import_refuses_bad_files_and_second_imports() {
    let app = App::new().await;
    let try_import = |terms: Value| {
        let db = app.db.clone();
        async move {
            import(
                &db,
                "example",
                "見本の用語集",
                "",
                terms.to_string().as_bytes(),
            )
            .await
        }
    };
    let mut terms = entries();
    terms[0]["fullyQualifiedName"] = json!("other.alpha-term");
    terms[1]["version"] = json!("2.00");
    terms[2]["name"] = json!("beta-term");
    terms[2]["fullyQualifiedName"] = json!("example.beta-term");
    terms[2]["displayName"] = json!("");
    match try_import(Value::from(terms))
        .await
        .expect_err("合わない項")
    {
        ImportError::Entries(lines) => {
            assert_eq!(lines.len(), 3, "{lines:?}");
            assert!(lines[0].starts_with("other.alpha-term: fullyQualifiedName"));
            assert!(lines[1].starts_with("example.beta-term: version 2.00"));
            assert!(lines[2].starts_with("example.beta-term: displayName"));
        }
        other => panic!("{other}"),
    }
    let mut terms = entries();
    terms[2]["name"] = json!("beta-term");
    terms[2]["fullyQualifiedName"] = json!("example.beta-term");
    assert!(matches!(
        try_import(Value::from(terms)).await,
        Err(ImportError::Entries(lines)) if lines == ["example.beta-term: 同じ名の項が 2 つ在る"]
    ));
    // 読む人の見る字を違える字（制御字・見えない字）は、取り込みでも受けない。
    let mut terms = entries();
    terms[0]["description"] = json!("説明。\u{e0041}\u{e0042}");
    terms[1]["displayName"] = json!("表示\n名");
    terms[2]["synonyms"] = json!(["別\u{202e}名"]);
    match try_import(Value::from(terms))
        .await
        .expect_err("書けない字")
    {
        ImportError::Entries(lines) => {
            assert_eq!(lines.len(), 3, "{lines:?}");
            assert!(lines[0].contains("description") && lines[0].contains("U+E0041"));
            assert!(lines[1].contains("displayName") && lines[1].contains("U+000A"));
            assert!(lines[2].contains("synonyms") && lines[2].contains("U+202E"));
        }
        other => panic!("{other}"),
    }
    // 知らない欄・欠けた欄・並びでない物は読まない。
    let mut terms = entries();
    terms[0]["owner"] = json!("example-user");
    assert!(matches!(
        try_import(Value::from(terms)).await,
        Err(ImportError::Parse(_))
    ));
    let mut terms = entries();
    terms[0].as_object_mut().expect("項").remove("synonyms");
    assert!(matches!(
        try_import(Value::from(terms)).await,
        Err(ImportError::Parse(_))
    ));
    assert!(matches!(
        try_import(json!({ "terms": [] })).await,
        Err(ImportError::Parse(_))
    ));
    // 用語集の名・表示名が決まりに合わない。
    for (glossary, display_name) in [("Example", "見本"), ("example", "")] {
        assert!(matches!(
            import(&app.db, glossary, display_name, "", b"[]").await,
            Err(ImportError::Glossary(_))
        ));
    }
    // ここまで、何も書かれていない。
    let (_, _, body) = app.get("/api/glossaries").await;
    assert_eq!(body["glossaries"], json!([]));

    try_import(Value::from(entries())).await.expect("1 度目");
    assert!(matches!(
        try_import(Value::from(entries())).await,
        Err(ImportError::Exists(glossary)) if glossary == "example"
    ));
    let (_, _, body) = app.get("/api/glossaries/example/terms").await;
    assert_eq!(
        names(&body["terms"]),
        ["alpha-term", "beta-term", "sample-term"]
    );
}

#[tokio::test]
async fn glossaries_read_with_their_latest_revision() {
    let app = App::with_example().await;
    import(&app.db, "another", "another", "", b"[]")
        .await
        .expect("空の用語集");
    let (status, _, body) = app.get("/api/glossaries").await;
    assert_eq!(status, StatusCode::OK);
    let glossaries = body["glossaries"].as_array().expect("並び");
    assert_eq!(names(&body["glossaries"]), ["another", "example"]);
    assert_eq!(glossaries[1]["displayName"], "見本の用語集");
    assert_eq!(glossaries[1]["description"], "作り物の用語集。");
    assert_eq!(glossaries[1]["revision"], 1);

    // ページ送り: 1 つずつ。
    let (_, _, first) = app.get("/api/glossaries?maxResults=1").await;
    assert_eq!(names(&first["glossaries"]), ["another"]);
    assert_eq!(first["nextToken"], "another");
    let (_, _, second) = app
        .get("/api/glossaries?maxResults=1&nextToken=another")
        .await;
    assert_eq!(names(&second["glossaries"]), ["example"]);
    assert!(second.get("nextToken").is_none());

    let (status, _, body) = app.get("/api/glossaries/example").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["glossary"], glossaries[1]);
    let (status, kind, _) = app.get("/api/glossaries/missing").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(kind.as_deref(), Some("NotFound"));
    // 名の形に合わない物は、定義が断る。
    let (status, kind, _) = app.get("/api/glossaries/Example").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(kind.as_deref(), Some("ValidationException"));

    // バージョンを足すと、新しいバージョンが今の用語集になり、履歴は新しい順に並ぶ。
    let pool = app.writer().await;
    sqlx::query(
        "insert into glossary_revisions (glossary, revision, display_name, description, source, decided_by, created_at) \
         values ('example', 2, '見本の用語集（改）', '直した説明。', 'create', 'system:test', '2027-01-01T00:00:02.000Z')",
    )
    .execute(&pool)
    .await
    .expect("バージョンを足す");
    pool.close().await;
    let (_, _, body) = app.get("/api/glossaries/example").await;
    assert_eq!(body["glossary"]["displayName"], "見本の用語集（改）");
    assert_eq!(body["glossary"]["revision"], 2);
    assert_eq!(body["glossary"]["updatedAt"], "2027-01-01T00:00:02Z");
    let (status, _, body) = app
        .get("/api/glossaries/example/revisions?maxResults=1")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["revisions"][0]["revision"], 2);
    assert_eq!(body["revisions"][0]["source"], "create");
    assert_eq!(body["nextToken"], "2");
    let (_, _, body) = app
        .get("/api/glossaries/example/revisions?maxResults=1&nextToken=2")
        .await;
    assert_eq!(body["revisions"][0]["revision"], 1);
    assert_eq!(body["revisions"][0]["source"], "import");
    assert_eq!(body["revisions"][0]["displayName"], "見本の用語集");
    assert!(body.get("nextToken").is_none());
    let (status, _, _) = app.get("/api/glossaries/missing/revisions").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) = app
        .get("/api/glossaries/example/revisions?nextToken=zero")
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn term_lists_page_with_tokens() {
    let app = App::with_example().await;
    let (status, _, first) = app.get("/api/glossaries/example/terms?maxResults=2").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(names(&first["terms"]), ["alpha-term", "beta-term"]);
    assert_eq!(first["nextToken"], "beta-term");
    let (_, _, second) = app
        .get("/api/glossaries/example/terms?maxResults=2&nextToken=beta-term")
        .await;
    assert_eq!(names(&second["terms"]), ["sample-term"]);
    assert!(second.get("nextToken").is_none());
    // ちょうど 1 ページに収まる時は、印を返さない。
    let (_, _, exact) = app.get("/api/glossaries/example/terms?maxResults=3").await;
    assert_eq!(exact["terms"].as_array().map(Vec::len), Some(3));
    assert!(exact.get("nextToken").is_none());

    for uri in [
        "/api/glossaries/example/terms?nextToken=Not%20A%20Name",
        "/api/glossaries/example/terms?maxResults=0",
        "/api/glossaries/example/terms?maxResults=101",
    ] {
        let (status, kind, _) = app.get(uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
        assert_eq!(kind.as_deref(), Some("ValidationException"), "{uri}");
    }
    let (status, _, _) = app.get("/api/glossaries/example/terms/missing").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _, _) = app.get("/api/glossaries/missing/terms/alpha-term").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// いちばん新しいバージョンが今の用語で、そのバージョンが消した印を持てば、用語は読む口から消える（履歴には残る）。
#[tokio::test]
async fn newest_revision_wins_and_deleted_terms_disappear() {
    let app = App::with_example().await;
    app.add_revision(13, "直した作り物の説明。", false).await;
    let (status, _, body) = app.get("/api/glossaries/example/terms/sample-term").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["term"]["version"], "1.3");
    assert_eq!(body["term"]["description"], "直した作り物の説明。");
    assert_eq!(body["term"]["updatedAt"], "2027-01-01T00:00:01Z");
    let (_, _, body) = app.get("/api/glossaries/example/terms").await;
    assert_eq!(
        names(&body["terms"]),
        ["alpha-term", "beta-term", "sample-term"]
    );
    assert_eq!(body["terms"][2]["version"], "1.3");

    // 履歴は新しい順。前のバージョンは、前の文のまま読める。
    let uri = "/api/glossaries/example/terms/sample-term/revisions";
    let (status, _, first) = app.get(&format!("{uri}?maxResults=1")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["revisions"][0]["version"], "1.3");
    assert_eq!(first["revisions"][0]["source"], "proposal");
    assert_eq!(first["revisions"][0]["deleted"], false);
    assert_eq!(first["nextToken"], "1.3");
    let (_, _, second) = app.get(&format!("{uri}?maxResults=1&nextToken=1.3")).await;
    assert_eq!(second["revisions"][0]["version"], "1.2");
    assert_eq!(second["revisions"][0]["source"], "import");
    assert_eq!(
        second["revisions"][0]["description"],
        "三つ目の作り物の説明。"
    );
    assert!(second.get("nextToken").is_none());
    let (status, _, body) = app.get(&format!("{uri}/1.2")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["revision"], second["revisions"][0]);
    for (version, want) in [
        ("9.9", StatusCode::NOT_FOUND),
        ("0.0", StatusCode::BAD_REQUEST),
        ("1.23", StatusCode::BAD_REQUEST),
        ("latest", StatusCode::BAD_REQUEST),
    ] {
        let (status, _, _) = app.get(&format!("{uri}/{version}")).await;
        assert_eq!(status, want, "{version}");
    }
    let (status, _, _) = app.get(&format!("{uri}?nextToken=latest")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _, _) = app
        .get("/api/glossaries/example/terms/missing/revisions")
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    app.add_revision(14, "直した作り物の説明。", true).await;
    let (status, kind, _) = app.get("/api/glossaries/example/terms/sample-term").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(kind.as_deref(), Some("NotFound"));
    let (_, _, body) = app.get("/api/glossaries/example/terms").await;
    assert_eq!(names(&body["terms"]), ["alpha-term", "beta-term"]);
    // 探しても出ない（説明の中でこの名を指す別の用語だけが当たる）。
    let (_, _, body) = app.get("/api/terms?q=sample-term").await;
    assert_eq!(names(&body["terms"]), ["alpha-term"]);
    let (status, _, body) = app.get(uri).await;
    assert_eq!(status, StatusCode::OK);
    let versions: Vec<(&str, bool)> = body["revisions"]
        .as_array()
        .expect("並び")
        .iter()
        .map(|r| {
            (
                r["version"].as_str().expect("バージョン"),
                r["deleted"].as_bool().expect("印"),
            )
        })
        .collect();
    assert_eq!(versions, [("1.4", true), ("1.3", false), ("1.2", false)]);
}

#[tokio::test]
async fn search_matches_name_display_name_synonyms_and_description() {
    let app = App::with_example().await;
    let other = json!([{
        "fullyQualifiedName": "another.sample-term", "name": "sample-term", "displayName": "別の見本",
        "status": "Approved", "version": "0.1", "synonyms": ["Needle in a synonym"], "description": "別の用語集の作り物。"
    }]);
    import(
        &app.db,
        "another",
        "another",
        "",
        other.to_string().as_bytes(),
    )
    .await
    .expect("2 つ目の用語集");
    let found = |uri: &'static str| {
        let app = &app;
        async move {
            let (status, _, body) = app.get(uri).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            let fqns: Vec<String> = body["terms"]
                .as_array()
                .expect("並び")
                .iter()
                .map(|t| t["fullyQualifiedName"].as_str().expect("FQN").to_owned())
                .collect();
            (fqns, body.get("nextToken").cloned())
        }
    };
    // 名（英字は大文字・小文字を問わない）。
    assert_eq!(found("/api/terms?q=ALPHA").await.0, ["example.alpha-term"]);
    // 表示名・別名・説明。FQN の順に並ぶ。
    assert_eq!(
        found("/api/terms?q=%E8%A6%8B%E6%9C%AC").await.0,
        [
            "another.sample-term",
            "example.alpha-term",
            "example.sample-term"
        ]
    );
    assert_eq!(
        found("/api/terms?q=needle").await.0,
        ["another.sample-term", "example.beta-term"]
    );
    assert_eq!(
        found("/api/terms?q=first%20sample").await.0,
        ["example.alpha-term"]
    );
    // 用語集で絞る。無い用語集は、空の答え。
    assert_eq!(
        found("/api/terms?q=needle&glossary=example").await.0,
        ["example.beta-term"]
    );
    assert_eq!(
        found("/api/terms?q=needle&glossary=missing").await.0,
        Vec::<String>::new()
    );
    // 別名は 1 つずつ探す（並びをまたいだ字 `","` は当たらない）。LIKE の記号（`%`・`_`）も、字として探す。
    for uri in [
        "/api/terms?q=%22%2C%22",
        "/api/terms?q=%25",
        "/api/terms?q=_",
    ] {
        assert_eq!(found(uri).await.0, Vec::<String>::new(), "{uri}");
    }
    // ページ送り: 用語集をまたいで続く。
    let (first, token) = found("/api/terms?q=term&maxResults=2").await;
    assert_eq!(first, ["another.sample-term", "example.alpha-term"]);
    assert_eq!(token, Some(json!("example.alpha-term")));
    let (second, token) =
        found("/api/terms?q=term&maxResults=2&nextToken=example.alpha-term").await;
    assert_eq!(second, ["example.beta-term", "example.sample-term"]);
    assert_eq!(token, None);

    for uri in [
        "/api/terms",
        "/api/terms?q=",
        "/api/terms?q=a&nextToken=nodot",
    ] {
        let (status, kind, _) = app.get(uri).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
        assert_eq!(kind.as_deref(), Some("ValidationException"), "{uri}");
    }
}

/// 足すだけの表は、DB が書き替えと消しを断る。
#[tokio::test]
async fn append_only_tables_refuse_update_and_delete() {
    let app = App::with_example().await;
    app.add_revision(13, "直した作り物の説明。", false).await;
    let pool = app.writer().await;
    sqlx::query(
        "insert into decisions (proposal, outcome, decider_subject, decider_username, decider_issuer, \
         result_version, created_at) \
         values ('proposal-13', 'approved', 'user:idp/00000000-0000-4000-8000-000000000002', 'example-approver', \
         'http://idp.example', 13, '2027-01-01T00:00:01.000Z')",
    )
    .execute(&pool)
    .await
    .expect("決めを足す");
    for table in [
        "glossaries",
        "glossary_revisions",
        "term_revisions",
        "proposals",
        "decisions",
    ] {
        for sql in [
            format!("update {table} set created_at = 'x'"),
            format!("delete from {table}"),
        ] {
            let error = sqlx::query(sqlx::AssertSqlSafe(sql.clone()))
                .execute(&pool)
                .await
                .expect_err("断る")
                .to_string();
            assert!(
                error.contains(&format!("append-only: {table}")),
                "{sql}: {error}"
            );
        }
    }
    // 決めは提案 1 つに 1 つまで。
    let second = sqlx::query(
        "insert into decisions (proposal, outcome, decider_subject, decider_username, decider_issuer, created_at) \
         values ('proposal-13', 'rejected', 's', 'u', 'i', '2027-01-01T00:00:02.000Z')",
    )
    .execute(&pool)
    .await;
    assert!(second.is_err());
    pool.close().await;
}

/// 控えは、開ける SQLite の file で返り、一時の file を残さない。
#[tokio::test]
async fn backup_returns_a_database() {
    let app = App::with_example().await;
    let response = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/backup")
                .header("host", "127.0.0.1")
                .body(Body::empty())
                .expect("要求"),
        )
        .await
        .expect("答える");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()["content-type"],
        "application/vnd.sqlite3"
    );
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("本文")
        .to_bytes();
    assert!(bytes.starts_with(b"SQLite format 3\0"));
    let names: Vec<String> = std::fs::read_dir(&app.dir.0)
        .expect("folder")
        .map(|e| e.expect("名").file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.iter().all(|n| !n.contains(".backup-")), "{names:?}");

    // 控えを開くと、取り込んだ用語が読める。
    let copy = app.dir.0.join("copy.db");
    std::fs::write(&copy, &bytes).expect("控えを置く");
    let pool = SqlitePoolOptions::new()
        .connect_with(SqliteConnectOptions::new().filename(&copy))
        .await
        .expect("控えを開く");
    let terms: i64 = sqlx::query_scalar("select count(*) from term_revisions")
        .fetch_one(&pool)
        .await
        .expect("数える");
    assert_eq!(terms, 3);
    pool.close().await;
}

/// 控えの道は、browser の中のページからの要求（`Origin` か、`none` でない `Sec-Fetch-Site`）を控えを作る前に断り、
/// HEAD では控えを作らない。読む接続を全て握っておき（作ろうとする要求は待って 503 になる。対照）、断る答えと HEAD が
/// それでも 403・200 で返ることで、作ろうとしていないことを見る。
#[tokio::test]
async fn backup_refuses_pages_and_head() {
    let app = App::new().await;
    let router = glossary_server::app_with(
        app.db.clone(),
        std::sync::Arc::new(glossary_server::gate::Gate::closed()),
        std::time::Duration::from_millis(500),
    );
    let mut held = Vec::new();
    for _ in 0..glossary_server::db::READS {
        held.push(app.db.read().acquire().await.expect("読む接続"));
    }
    let send = |method: Method, headers: &[(&str, &str)]| {
        let mut request = Request::builder()
            .method(method)
            .uri("/api/backup")
            .header("host", "127.0.0.1");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let router = router.clone();
        let request = request.body(Body::empty()).expect("要求");
        async move {
            let response = router.oneshot(request).await.expect("答える");
            let status = response.status();
            let content_type = response.headers().get("content-type").cloned();
            let bytes = response
                .into_body()
                .collect()
                .await
                .expect("本文")
                .to_bytes();
            (status, content_type, bytes)
        }
    };
    let refused: &[&[(&str, &str)]] = &[
        &[("origin", "http://example.com")],
        &[("origin", "null")],
        &[("sec-fetch-site", "cross-site")],
        &[("sec-fetch-site", "Cross-Site")],
        &[("sec-fetch-site", "same-site")],
        &[("sec-fetch-site", "same-origin")],
        &[("sec-fetch-site", "something-new")],
        &[("sec-fetch-site", "")],
        &[("sec-fetch-site", "none, same-site")],
        &[("sec-fetch-site", "none"), ("sec-fetch-site", "same-site")],
    ];
    for headers in refused {
        for method in [Method::GET, Method::HEAD] {
            let (status, _, bytes) = send(method.clone(), headers).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {headers:?}");
            if method == Method::HEAD {
                assert!(bytes.is_empty(), "{headers:?}");
            }
        }
    }
    // HEAD（`none` も）は、握ったままでも作らずに header だけを返す。
    for headers in [&[][..], &[("sec-fetch-site", "none")][..]] {
        let (status, content_type, bytes) = send(Method::HEAD, headers).await;
        assert_eq!(status, StatusCode::OK, "{headers:?}");
        assert_eq!(
            content_type.expect("content-type"),
            "application/vnd.sqlite3"
        );
        assert!(bytes.is_empty());
    }
    let names: Vec<String> = std::fs::read_dir(&app.dir.0)
        .expect("folder")
        .map(|e| e.expect("名").file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.iter().all(|n| !n.contains(".backup-")), "{names:?}");
    // 対照: 同じ握り方で、作ろうとする要求は待って 503 になる。
    let (status, _, _) = send(Method::GET, &[]).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    drop(held);
}

/// 副命令 `import`（binary）: file と標準入力から取り込め、承認されていない項では 1 で止まり、使い方の誤りは 2 で終わる。
#[tokio::test]
async fn import_subcommand_reads_a_file_or_stdin() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let dir = common::TempDir::new();
    let db = dir.0.join("glossary-server.db");
    let file = dir.0.join("example.json");
    std::fs::write(&file, EXAMPLE).expect("材料を置く");
    let file = file.to_string_lossy().into_owned();
    let run = |args: &[&str], stdin: &str| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_glossary-server"))
            .args(args)
            .env("GLOSSARY_SERVER_DB", &db)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("binary を起こす");
        child
            .stdin
            .take()
            .expect("標準入力")
            .write_all(stdin.as_bytes())
            .expect("標準入力に書く");
        let output = child.wait_with_output().expect("終わりを待つ");
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };

    let (code, stdout, stderr) = run(
        &[
            "import",
            "--glossary",
            "example",
            "--display-name",
            "見本の用語集",
            &file,
        ],
        "",
    );
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(stdout, "取り込んだ: 用語集 example（用語 3 つ）\n");

    let draft = json!([{
        "fullyQualifiedName": "another.sample-term", "name": "sample-term", "displayName": "別の見本",
        "status": "Draft", "version": "0.1", "synonyms": [], "description": "承認されていない作り物。"
    }])
    .to_string();
    let (code, stdout, stderr) = run(&["import", "--glossary", "another", "-"], &draft);
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(stderr.contains("another.sample-term（Draft）"), "{stderr}");
    let (code, _, stderr) = run(&["import", "--glossary", "another", "-"], "[]");
    assert_eq!(code, Some(0), "{stderr}");
    let (code, _, stderr) = run(&["import", "--glossary", "example", &file], "");
    assert_eq!(code, Some(1));
    assert!(stderr.contains("もう在る"), "{stderr}");
    let (code, _, stderr) = run(&["import", "--glossary", "third", "missing.json"], "");
    assert_eq!(code, Some(1), "{stderr}");

    // 使い方の誤りは、何も書かずに 2 で終わる。
    for args in [
        &["import"][..],
        &["import", "--glossary"],
        &["import", "--glossary", "third"],
        &["import", "--glossary", "third", "a.json", "b.json"],
        &["import", "--glossary", "third", "--glossary", "fourth", "-"],
        &["import", "--unknown", "x", "-"],
        &["serve"],
        &["--help"],
    ] {
        let (code, _, stderr) = run(args, "[]");
        assert_eq!(code, Some(2), "{args:?}");
        assert!(stderr.starts_with("使い方:"), "{args:?}: {stderr}");
    }

    // 取り込んだ物は、同じ DB を開いた server から読める。
    let db = std::sync::Arc::new(glossary_server::db::Db::open(&db).await.expect("DB を開く"));
    let app = App {
        router: glossary_server::app(
            db.clone(),
            std::sync::Arc::new(glossary_server::gate::Gate::closed()),
        ),
        db,
        dir,
    };
    let (_, _, body) = app.get("/api/glossaries").await;
    assert_eq!(names(&body["glossaries"]), ["another", "example"]);
    assert_eq!(body["glossaries"][0]["displayName"], "another");
    assert_eq!(body["glossaries"][1]["displayName"], "見本の用語集");
    let (_, _, body) = app.get("/api/glossaries/example/terms").await;
    assert_eq!(
        names(&body["terms"]),
        ["alpha-term", "beta-term", "sample-term"]
    );
}
