//! CLI の試験: 本物の server（crates/server の Router）を空いた口で起こし、偽の IdP（サインインの道つき）と
//! 偽の authzdesk を相手に、CLI の `run` でサインインから承認までを通す。
// 試験の道具は、一時の folder と file の mode を見るのに同期の std::fs を使う（clippy.toml の断りを外す）。
#![allow(clippy::disallowed_methods)]

#[path = "../../server/tests/common/mod.rs"]
mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clap::Parser;
use common::authzdesk::{self, FakeAuthzdesk};
use common::idp::{self, FakeIdp};
use common::{App, TempDir};
use glossary_cli::{Cli, Env, run, store};
use glossary_server::config::AccessSettings;
use glossary_server::gate::Gate;
use glossary_server::import::import;
use serde_json::{Value, json};
use sqlx::Connection as _;

/// 作り物の人（sub と名）。
type Person = (&'static str, &'static str);
/// 編集者（`example` に提案できる）。
const EDITOR: Person = ("00000000-0000-4000-8000-000000000001", "editor");
/// 管理者（`example` に提案も承認もできる）。
const MANAGER: Person = ("00000000-0000-4000-8000-000000000002", "manager");

/// 「今」（2027-01-01T00:00:00Z）。
const NOW: u64 = 1_798_761_600;

const EXAMPLE: &str = r#"[
    {"fullyQualifiedName": "example.sample-term", "name": "sample-term", "displayName": "見本の用語",
     "status": "Approved", "version": "0.3", "synonyms": ["見本"], "description": "作り物の用語。"}
]"#;

/// browser の代わり。
#[derive(Clone, Copy)]
enum Browser {
    /// 認可の道を開き、IdP の送る戻り先へ進む（人が browser でサインインした形）。
    Follows,
    /// 認可の道を開かず、別の state の戻りと、state の無い断りの戻りを打つ（ほかのページが戻りを偽った形）。
    Forges,
    /// 何もしない（戻りが来ない）。
    Idle,
}

struct World {
    url: String,
    idp: FakeIdp,
    _authz: FakeAuthzdesk,
    app: App,
    home: TempDir,
    said: Arc<Mutex<Vec<String>>>,
}

fn subject(person: Person) -> String {
    format!("user:idp/{}", person.0)
}

async fn world() -> World {
    let idp = idp::start_direct().await;
    let authz = authzdesk::start().await;
    let settings = AccessSettings {
        issuer: idp.issuer(),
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
    for person in [EDITOR, MANAGER] {
        authz.grant(&subject(person), "can_edit", "glossary/default/example");
    }
    authz.grant(&subject(MANAGER), "can_manage", "glossary/default/example");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("口を取る");
    let url = format!("http://{}", listener.local_addr().expect("口を読む"));
    let router = app.router.clone();
    tokio::spawn(async move {
        axum::serve(listener, router).await.expect("server が動く");
    });
    World {
        url,
        idp,
        _authz: authz,
        app,
        home: TempDir::new(),
        said: Arc::default(),
    }
}

impl World {
    fn token_file(&self) -> PathBuf {
        self.home
            .0
            .join("config")
            .join("glossary-server")
            .join("token.json")
    }

    fn env(&self, browser: Browser, now: u64) -> Env {
        let config = self.home.0.join("config").display().to_string();
        let issuer = self.idp.issuer();
        let said = self.said.clone();
        Env {
            get: Box::new(move |name| match name {
                "XDG_CONFIG_HOME" => Some(config.clone()),
                "GLOSSARY_IDP_ISSUER" => Some(issuer.clone()),
                "GLOSSARY_IDP_CLIENT_ID" => Some(idp::CLIENT_ID.to_owned()),
                // 試験は、共有の口（8827）で待たない。空いた口を使う。
                "GLOSSARY_LOGIN_PORT" => Some("0".to_owned()),
                _ => None,
            }),
            now,
            say: Box::new(move |text| said.lock().unwrap().push(text.to_owned())),
            browser: Box::new(move |url| {
                let url = url.to_owned();
                tokio::spawn(async move {
                    let http = reqwest::Client::builder()
                        .redirect(reqwest::redirect::Policy::none())
                        .build()
                        .unwrap();
                    match browser {
                        Browser::Follows => {
                            let response = http.get(&url).send().await.unwrap();
                            assert_eq!(response.status(), 302, "認可の道が戻り先へ送る");
                            let back = response.headers()["location"].to_str().unwrap().to_owned();
                            let page = http.get(&back).send().await.unwrap();
                            assert_eq!(page.status(), 200);
                            assert!(page.text().await.unwrap().contains("サインインできました"));
                        }
                        Browser::Forges => {
                            let query = idp::pairs(url.split_once('?').unwrap().1);
                            for forged in ["code=stolen&state=forged", "error=access_denied"] {
                                let back = format!("{}?{forged}", query["redirect_uri"]);
                                let page = http.get(&back).send().await.unwrap();
                                assert_eq!(page.status(), 400);
                            }
                        }
                        Browser::Idle => {}
                    }
                });
                Ok(())
            }),
        }
    }

    /// 命令を流す（「今」は [`NOW`]。browser は人がサインインした形）。
    async fn glossary(&self, args: &[&str]) -> Result<String, String> {
        self.glossary_with(args, Browser::Follows, NOW).await
    }

    async fn glossary_with(
        &self,
        args: &[&str],
        browser: Browser,
        now: u64,
    ) -> Result<String, String> {
        let mut argv = vec!["glossary", "--url", &self.url];
        argv.extend_from_slice(args);
        let cli = Cli::try_parse_from(argv).map_err(|e| e.to_string())?;
        run(cli, &self.env(browser, now))
            .await
            .map_err(|e| e.to_string())
    }

    /// `who` が、用語の説明を直す提案を出す（CLI に提案を出す命令は無いので、API を直に呼ぶ）。
    async fn propose(&self, who: Person, id: &str, description: &str) {
        let response = reqwest::Client::new()
            .put(format!("{}/api/proposals/{id}", self.url))
            .bearer_auth(self.idp.token_for(who.0, who.1))
            .json(&json!({
                "glossary": "example",
                "kind": "term_update",
                "term": "sample-term",
                "baseVersion": "0.3",
                "displayName": "見本の用語",
                "description": description,
                "synonyms": ["見本"],
                "reason": "説明を足す",
            }))
            .send()
            .await
            .expect("提案を送る");
        let status = response.status();
        let body: Value = response.json().await.expect("答えが JSON");
        assert_eq!(status, 200, "{body}");
    }

    async fn term(&self) -> Value {
        reqwest::get(format!(
            "{}/api/glossaries/example/terms/sample-term",
            self.url
        ))
        .await
        .expect("用語を読む")
        .json::<Value>()
        .await
        .expect("答えが JSON")["term"]
            .clone()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn サインインして_承認待ちを見て_承認する() {
    let w = world().await;
    w.propose(EDITOR, "proposal-0001", "直した説明。").await;

    // 読む命令に、サインインは要らない。
    let list = w.glossary(&["proposals"]).await.unwrap();
    assert!(list.contains("proposal-0001"), "{list}");
    assert!(
        list.contains("承認待ち") && list.contains("example.sample-term"),
        "{list}"
    );
    assert!(
        list.contains("editor") && list.contains("説明を足す"),
        "{list}"
    );
    let shown = w.glossary(&["show", "proposal-0001"]).await.unwrap();
    assert!(shown.contains("説明（今）:\n    作り物の用語。"), "{shown}");
    assert!(shown.contains("説明（提案）:\n    直した説明。"), "{shown}");
    assert!(
        shown.contains("表示名: 変えない") && shown.contains("別名: 変えない"),
        "{shown}"
    );
    assert!(shown.contains("もとにした版: 0.3"), "{shown}");

    // 書く命令は、サインインの前は断る（server には送らない）。
    let refused = w.glossary(&["approve", "proposal-0001"]).await.unwrap_err();
    assert!(refused.contains("glossary login"), "{refused}");

    // サインインする（認可 code + PKCE）。
    w.idp.sign_in_as(MANAGER.0, MANAGER.1);
    let out = w.glossary(&["login"]).await.unwrap();
    assert!(
        out.contains("サインインした（期限: 2027-01-01T01:00:00Z）"),
        "{out}"
    );
    let asked = w.idp.authorize_requests();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0]["response_type"], "code");
    assert_eq!(asked[0]["code_challenge_method"], "S256");
    assert_eq!(asked[0]["scope"], "openid");
    assert_eq!(asked[0]["client_id"], idp::CLIENT_ID);
    assert!(
        asked[0]["redirect_uri"].starts_with("http://127.0.0.1:"),
        "{asked:?}"
    );
    assert!(asked[0]["redirect_uri"].ends_with("/callback"), "{asked:?}");
    assert!(asked[0]["state"].len() >= 20 && asked[0]["code_challenge"].len() == 43);
    // 開く URL は、途中の知らせにも出る（browser が開かない時に、人が開く）。
    assert!(w.said.lock().unwrap()[0].contains("/pool/oauth2/authorize?"));

    // 控えは、持ち主だけが読める（folder 700・file 600）。
    let file = w.token_file();
    let mode =
        |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&file), 0o600);
    assert_eq!(mode(file.parent().unwrap()), 0o700);
    let saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(saved["issuer"], w.idp.issuer());
    assert_eq!(saved["expires_at"], NOW + 3600);
    assert!(saved.get("refresh_token").is_none());

    let me = w.glossary(&["whoami"]).await.unwrap();
    assert!(
        me.starts_with(&format!("manager（{}）", subject(MANAGER))),
        "{me}"
    );
    assert!(me.contains("example: 提案・承認"), "{me}");

    // 承認すると、読む口の文が替わる。
    assert_eq!(w.term().await["description"], "作り物の用語。");
    let out = w
        .glossary(&["approve", "proposal-0001", "--comment", "よい"])
        .await
        .unwrap();
    assert!(
        out.starts_with("承認した: proposal-0001（example.sample-term）"),
        "{out}"
    );
    assert!(
        out.contains("決めた者: manager") && out.contains("できた版: 0.4"),
        "{out}"
    );
    assert!(out.contains("添え書き: よい"), "{out}");
    let term = w.term().await;
    assert_eq!(term["description"], "直した説明。");
    assert_eq!(term["version"], "0.4");

    // 承認待ちは空になり、承認した提案は状態で引ける。
    assert_eq!(w.glossary(&["proposals"]).await.unwrap(), "提案は無い\n");
    let approved = w
        .glossary(&["proposals", "--status", "approved", "--json"])
        .await
        .unwrap();
    let approved: Value = serde_json::from_str(&approved).unwrap();
    assert_eq!(approved[0]["id"], "proposal-0001");
    assert_eq!(approved[0]["decision"]["resultVersion"], "0.4");

    // 控えを消すと、書く命令はまた断る。
    let out = w.glossary(&["logout"]).await.unwrap();
    assert!(out.starts_with("サインインの控えを消した"), "{out}");
    assert!(!file.exists());
    assert_eq!(
        w.glossary(&["logout"]).await.unwrap(),
        "サインインの控えは無い\n"
    );
    assert!(w.glossary(&["whoami"]).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn 却下と_server_の断りを_人の字で出す() {
    let w = world().await;
    w.propose(EDITOR, "proposal-0001", "直した説明。").await;
    w.propose(EDITOR, "proposal-0002", "別の説明。").await;
    w.propose(EDITOR, "proposal-0003", "古い版をもとにした説明。")
        .await;

    // 出した者は、自分の提案を承認できない（server が 403 で断り、その訳を出す）。
    w.idp.sign_in_as(EDITOR.0, EDITOR.1);
    w.glossary(&["login"]).await.unwrap();
    let refused = w.glossary(&["approve", "proposal-0001"]).await.unwrap_err();
    assert!(refused.starts_with("approve: "), "{refused}");
    assert!(refused.contains("権限がありません"), "{refused}");

    // 管理者でサインインし直すと、控えが替わる。却下は、読む口の文を替えない。
    w.idp.sign_in_as(MANAGER.0, MANAGER.1);
    w.glossary(&["login"]).await.unwrap();
    let out = w
        .glossary(&["reject", "proposal-0001", "--comment", "言い回しを直す"])
        .await
        .unwrap();
    assert!(out.starts_with("却下した: proposal-0001"), "{out}");
    assert!(out.contains("状態: 却下"), "{out}");
    assert_eq!(w.term().await["version"], "0.3");

    // 決めの済んだ提案は、今の文と並べずに出す。
    let shown = w.glossary(&["show", "proposal-0001"]).await.unwrap();
    assert!(
        shown.contains("状態: 却下") && shown.contains("添え書き: 言い回しを直す"),
        "{shown}"
    );
    assert!(!shown.contains("（今）"), "{shown}");

    // 正本が先に進んだ提案は、show が知らせ、承認は server が 409 で断る。
    w.glossary(&["approve", "proposal-0002"]).await.unwrap();
    let shown = w.glossary(&["show", "proposal-0003"]).await.unwrap();
    assert!(
        shown.contains("⚠ もとにした版 0.3 は、今の版 0.4 と違う"),
        "{shown}"
    );
    let refused = w.glossary(&["approve", "proposal-0003"]).await.unwrap_err();
    assert!(refused.starts_with("approve: "), "{refused}");
    assert_eq!(w.term().await["description"], "別の説明。");

    // 無い提案。
    let missing = w.glossary(&["show", "proposal-9999"]).await.unwrap_err();
    assert!(missing.starts_with("show: "), "{missing}");
}

#[tokio::test(flavor = "multi_thread")]
async fn サインインは_偽の戻り_来ない戻り_塞がった口で止まり_控えを書かない() {
    let w = world().await;
    w.idp.sign_in_as(MANAGER.0, MANAGER.1);

    // 別の state の戻りと、state の無い断りの戻りは、戻りと見ない（400 で返し、待ち続ける。token の道には行かない）。
    let refused = w
        .glossary_with(&["login", "--wait", "1"], Browser::Forges, NOW)
        .await
        .unwrap_err();
    assert!(refused.contains("1 秒の内に戻りが来なかった"), "{refused}");
    assert!(w.idp.authorize_requests().is_empty());

    // 戻りが来なければ、待つ長さで止まる。
    let refused = w
        .glossary_with(&["login", "--wait", "1"], Browser::Idle, NOW)
        .await
        .unwrap_err();
    assert!(refused.contains("1 秒の内に戻りが来なかった"), "{refused}");

    // 口が塞がっていれば、ほかの口へ逃げずに止まる（browser も開かない）。
    let taken = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    let before = w.said.lock().unwrap().len();
    let refused = w.glossary(&["login", "--port", &port]).await.unwrap_err();
    assert!(
        refused.contains(&format!("127.0.0.1:{port} を開けない")),
        "{refused}"
    );
    assert_eq!(w.said.lock().unwrap().len(), before);

    // 届かない IdP。
    let refused = w
        .glossary(&["login", "--issuer", "http://127.0.0.1:1/pool"])
        .await
        .unwrap_err();
    assert!(refused.contains("に届かない"), "{refused}");

    // どれも、控えを書いていない。
    assert!(!w.token_file().exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn 切れた控えは使わず_環境変数の_token_は控えの代わりになる() {
    let w = world().await;
    w.idp.sign_in_as(MANAGER.0, MANAGER.1);
    w.glossary(&["login"]).await.unwrap();

    // 期限（1 時間）を過ぎた控えは、server に送らずに断る。
    let refused = w
        .glossary_with(&["whoami"], Browser::Idle, NOW + 3600)
        .await
        .unwrap_err();
    assert!(refused.contains("期限が切れた"), "{refused}");

    // 広い mode で残った控えも、書き直すと 600 になる。
    let file = w.token_file();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    w.glossary(&["login"]).await.unwrap();
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );

    // GLOSSARY_TOKEN が在れば、控えより先に使う。
    w.glossary(&["logout"]).await.unwrap();
    let token = w.idp.token_for(EDITOR.0, EDITOR.1);
    let mut env = w.env(Browser::Idle, NOW);
    let inner = env.get;
    env.get = Box::new(move |name| match name {
        "GLOSSARY_TOKEN" => Some(token.clone()),
        other => inner(other),
    });
    let cli = Cli::try_parse_from(["glossary", "--url", &w.url, "whoami", "--json"]).unwrap();
    let me: Value = serde_json::from_str(&run(cli, &env).await.unwrap()).unwrap();
    assert_eq!(me["username"], "editor");
    assert_eq!(me["glossaries"][0]["canPropose"], true);
    assert_eq!(me["glossaries"][0]["canApprove"], false);

    // token は、手元の server にだけ付ける（手元でない URL には、送らずに断る）。
    for url in [
        "http://example.com:8815",
        "http://127.0.0.1@example.com",
        "https://127.0.0.1:8815",
    ] {
        let cli =
            Cli::try_parse_from(["glossary", "--url", url, "approve", "proposal-0001"]).unwrap();
        let refused = run(cli, &env).await.unwrap_err().to_string();
        assert!(refused.contains("手元"), "{url}: {refused}");
    }

    // 壊れた控えは、形が違うと言って断る。
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, b"{").unwrap();
    let refused = w.glossary(&["whoami"]).await.unwrap_err();
    assert!(refused.contains("形が違う"), "{refused}");
    assert_eq!(store::FILE_MODE, 0o600);
}

#[tokio::test(flavor = "multi_thread")]
async fn 提案の字の制御字は_見える形に替えて出す() {
    let w = world().await;
    // 提案した者が、承認者の見る字をすり替えようとする: 行の頭へ戻って上書きする・字を隠す・画面を消す・字の向きを替える。
    let description = "無害な説明。\r悪い説明。\u{1b}[8m隠した字\u{1b}[0m\n2 行目\u{202e}逆向き";
    let response = reqwest::Client::new()
        .put(format!("{}/api/proposals/proposal-0001", w.url))
        .bearer_auth(w.idp.token_for(EDITOR.0, EDITOR.1))
        .json(&json!({
            "glossary": "example",
            "kind": "term_update",
            "term": "sample-term",
            "baseVersion": "0.3",
            "displayName": "見本の用語",
            "description": "直した説明。",
            "synonyms": ["見本"],
            "reason": "説明を直す",
            "note": "session example-1",
        }))
        .send()
        .await
        .expect("提案を送る");
    let status = response.status();
    assert_eq!(status, 200, "{}", response.text().await.unwrap());
    // server は、こういう字を受ける時に断る。CLI は、それに頼らず、出す時にも替える（前から在る字・ほかの道から
    // 入った字のため）。だから、材料は DB に直に置く。
    let file = w.app.dir.0.join("glossary-server.db");
    let mut planted = sqlx::SqliteConnection::connect(&format!("sqlite://{}", file.display()))
        .await
        .expect("DB を開く");
    let changed = sqlx::query(
        "update proposals set display_name = ?1, description = ?2, synonyms = ?3, reason = ?4, \
         proposer_note = ?5 where id = 'proposal-0001'",
    )
    .bind("見本\u{1b}[2J\nの用語")
    .bind(description)
    .bind(json!(["見本\r別名"]).to_string())
    .bind("訳\u{1b}[1A\r状態: 承認")
    .bind("名乗り\u{9b}31m")
    .execute(&mut planted)
    .await
    .expect("DB に置く");
    assert_eq!(changed.rows_affected(), 1);
    planted.close().await.expect("DB を閉じる");

    let risky = |text: &str| {
        text.chars()
            .filter(|c| (c.is_control() && *c != '\n') || ('\u{202a}'..='\u{202e}').contains(c))
            .collect::<String>()
    };
    for args in [
        &["show", "proposal-0001"][..],
        &["proposals"],
        &["show", "proposal-0001", "--json"],
        &["proposals", "--json"],
    ] {
        let out = w.glossary(args).await.unwrap();
        assert_eq!(risky(&out), "", "{args:?}: {out:?}");
    }
    let shown = w.glossary(&["show", "proposal-0001"]).await.unwrap();
    // 隠そうとした字も、上書きしようとした字も、そのまま見える。行分けは、説明の中だけに残る。
    assert!(
        shown.contains("    無害な説明。\\u{d}悪い説明。\\u{1b}[8m隠した字\\u{1b}[0m\n    2 行目\\u{202e}逆向き\n"),
        "{shown}"
    );
    assert!(
        shown.contains("  表示名（提案）: 見本\\u{1b}[2J\\u{a}の用語\n"),
        "{shown}"
    );
    assert!(
        shown.contains("  別名（提案）: 見本\\u{d}別名\n"),
        "{shown}"
    );
    assert!(
        shown.contains("訳: 訳\\u{1b}[1A\\u{d}状態: 承認\n"),
        "{shown}"
    );
    assert!(
        shown.contains("名乗り（確かめていない）: 名乗り\\u{9b}31m\n"),
        "{shown}"
    );
    // 「状態:」の行は、server の状態の 1 つだけ。
    assert_eq!(shown.matches("\n状態: ").count(), 1, "{shown}");

    // JSON は、中身を変えない。
    let raw = w
        .glossary(&["show", "proposal-0001", "--json"])
        .await
        .unwrap();
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["description"], description);
}
