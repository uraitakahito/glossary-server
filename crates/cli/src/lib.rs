//! glossary-server の CLI（`glossary`）。人が terminal から、承認待ちの提案を見て、承認・却下する。
//!
//! - server の URL は `--url` か、環境変数 `GLOSSARY_SERVER_URL`（既定 `http://127.0.0.1:8815`）。
//! - 読む命令（`proposals`・`show`）に token は要らない。書く命令（`approve`・`reject`）と `whoami` は、
//!   `glossary login`（[`login`]）の控え（[`store`]）の access token を付ける。環境変数 `GLOSSARY_TOKEN` に
//!   token を書けば、控えの代わりにそれを使う（script のため）。
//! - サインインの先は、`--issuer`・`--client-id` か、環境変数 `GLOSSARY_IDP_ISSUER`・`GLOSSARY_IDP_CLIENT_ID`。
//! - server から来た字は、terminal に出す前に、制御字などを見える形に替える（[`plain`]）。
pub mod login;
pub mod plain;
pub mod store;

use std::fmt::Write as _;
use std::time::Duration;

use aws_smithy_types::DateTime;
use aws_smithy_types::date_time::Format;
use clap::{Parser, Subcommand, ValueEnum};
use glossary_server_client::config::retry::RetryConfig;
use glossary_server_client::config::timeout::TimeoutConfig;
use glossary_server_client::config::{BehaviorVersion, SharedHttpClient, Token};
use glossary_server_client::error::{DisplayErrorContext, ProvideErrorMetadata, SdkError};
use glossary_server_client::types::{Decision, Proposal, ProposalKind, ProposalStatus};
use glossary_server_client::{Client, Config};

/// 1 度の送りにかけてよい長さ。server の時間切れ（5 秒。答えは 503）より長くして、server の 503 の訳を受ける。
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(6);
/// 1 つの命令（送り直しを含む）にかけてよい長さ。
const TIMEOUT: Duration = Duration::from_secs(20);
/// 送る回数の上限（時間切れ・503 など、送り直せば通る見込みの物だけ。書く操作は、同じ要求の送り直しで 2 重に書かれない）。
const ATTEMPTS: u32 = 3;

/// 既定の server の URL。
pub const DEFAULT_URL: &str = "http://127.0.0.1:8815";

#[derive(Parser, Debug)]
#[command(
    name = "glossary",
    about = "用語集の正本（glossary-server）の CLI: 承認待ちの提案を見て、承認・却下する",
    version
)]
pub struct Cli {
    /// server の URL（既定は環境変数 GLOSSARY_SERVER_URL、無ければ http://127.0.0.1:8815）。
    #[arg(long, global = true)]
    pub url: Option<String>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// browser で IdP にサインインし、access token を控える（書く命令と whoami が使う）。
    Login {
        /// IdP の issuer（既定は環境変数 GLOSSARY_IDP_ISSUER）。
        #[arg(long)]
        issuer: Option<String>,
        /// CLI の app client の id（既定は環境変数 GLOSSARY_IDP_CLIENT_ID）。
        #[arg(long)]
        client_id: Option<String>,
        /// 戻りを待つ 127.0.0.1 の口（既定は環境変数 GLOSSARY_LOGIN_PORT、無ければ 8827）。
        /// 替えるなら、IdP の app client の戻り先も同じ字に替える。
        #[arg(long)]
        port: Option<u16>,
        /// browser を開かない（出た URL を自分で開く）。
        #[arg(long)]
        no_browser: bool,
        /// 戻りを待つ秒。
        #[arg(long, default_value_t = login::DEFAULT_WAIT.as_secs(), hide = true)]
        wait: u64,
    },
    /// サインインの控えを消す。
    Logout,
    /// サインインした利用者と、用語集ごとにできる事（提案・承認）を出す。
    Whoami {
        /// JSON で出す。
        #[arg(long)]
        json: bool,
    },
    /// 提案を並べる（既定は承認待ち。新しい順）。
    Proposals {
        /// この用語集の提案だけ。
        #[arg(long)]
        glossary: Option<String>,
        /// この用語の提案だけ（--glossary と一緒に書く）。
        #[arg(long, requires = "glossary")]
        term: Option<String>,
        /// 状態。
        #[arg(long, value_enum, default_value_t = StatusFilter::Pending)]
        status: StatusFilter,
        /// JSON で出す。
        #[arg(long)]
        json: bool,
    },
    /// 提案 1 つを、今の正本の文と並べて出す。
    Show {
        /// 提案の id。
        id: String,
        /// JSON で出す（提案だけ）。
        #[arg(long)]
        json: bool,
    },
    /// 提案を承認する（読む口の文が替わる。自分の出した提案は承認できない）。
    Approve {
        /// 提案の id。
        id: String,
        /// 添え書き。
        #[arg(long)]
        comment: Option<String>,
    },
    /// 提案を却下する（読む口の文は替わらない）。
    Reject {
        /// 提案の id。
        id: String,
        /// 添え書き。
        #[arg(long)]
        comment: Option<String>,
    },
}

/// 一覧の状態の絞り。
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusFilter {
    /// 承認待ち。
    Pending,
    Approved,
    Rejected,
    Withdrawn,
    /// 絞らない。
    All,
}

impl StatusFilter {
    fn status(self) -> Option<ProposalStatus> {
        match self {
            StatusFilter::Pending => Some(ProposalStatus::Pending),
            StatusFilter::Approved => Some(ProposalStatus::Approved),
            StatusFilter::Rejected => Some(ProposalStatus::Rejected),
            StatusFilter::Withdrawn => Some(ProposalStatus::Withdrawn),
            StatusFilter::All => None,
        }
    }
}

/// 命令の失敗（人に見せる字）。
#[derive(Debug, PartialEq, Eq)]
pub struct Failure(pub String);

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Failure {}

/// server の誤りを、人に見せる字にする。
fn sdk<E>(what: &str, e: SdkError<E>) -> Failure
where
    E: ProvideErrorMetadata + std::error::Error + Send + Sync + 'static,
{
    match &e {
        SdkError::ServiceError(service) => {
            let status = service.raw().status().as_u16();
            let message = e.message().unwrap_or("（訳の字が無い）");
            let hint = match status {
                401 => "（glossary login でサインインし直す）",
                503 => "（少し待って、同じ命令を打ち直す）",
                _ => "",
            };
            // server の訳は、送った字を写すことがあるので、出せる字にする。
            Failure(format!("{what}: {}{hint}", plain::line(message)))
        }
        SdkError::DispatchFailure(_) | SdkError::TimeoutError(_) => Failure(format!(
            "{what}: server に繋がらない（GLOSSARY_SERVER_URL・--url を見る。起きているか: curl <URL>/healthz）: {}",
            DisplayErrorContext(&e)
        )),
        _ => Failure(format!("{what}: {}", DisplayErrorContext(&e))),
    }
}

/// server の client。`token` が在れば、`Authorization: Bearer` で付ける。
pub fn client(url: &str, token: Option<&str>) -> Client {
    let http: SharedHttpClient = aws_smithy_http_client::Builder::new()
        .pool_max_idle_per_host(0)
        .build_http();
    let mut config = Config::builder()
        .behavior_version(BehaviorVersion::latest())
        .endpoint_url(url)
        .http_client(http)
        .retry_config(RetryConfig::standard().with_max_attempts(ATTEMPTS))
        .timeout_config(
            TimeoutConfig::builder()
                .operation_attempt_timeout(ATTEMPT_TIMEOUT)
                .operation_timeout(TIMEOUT)
                .build(),
        );
    if let Some(token) = token {
        config = config.bearer_token(Token::new(token, None));
    }
    Client::from_conf(config.build())
}

/// 環境変数を読む手。
pub type Getter = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;
/// browser で URL を開く手。
pub type Opener = Box<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// 命令の周り（環境変数・「今」・途中の知らせ・browser）。試験は作り物を渡す。
pub struct Env {
    /// 環境変数を読む。
    pub get: Getter,
    /// 今（1970 年からの秒）。
    pub now: u64,
    /// 途中の知らせを出す（本物は stderr）。
    pub say: Box<dyn Fn(&str) + Send + Sync>,
    /// browser で URL を開く。
    pub browser: Opener,
}

impl Env {
    /// 本物の環境。
    pub fn real() -> Self {
        Env {
            get: Box::new(|name| std::env::var(name).ok()),
            now: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            say: Box::new(|text| eprintln!("{text}")),
            browser: Box::new(login::open_browser),
        }
    }

    fn var(&self, name: &str) -> Option<String> {
        (self.get)(name).filter(|value| !value.is_empty())
    }
}

/// URL の先が手元（`http://127.0.0.1`・`http://localhost`）か。server の入口の守りが通す `Host` と同じ 2 つ
/// （`[::1]` は、server が断るので手元と見ない）。
fn loopback(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    // `user@host` の形は受けない（`127.0.0.1@example.com` は手元でない）。
    if authority.contains('@') {
        return false;
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split_once(']').map_or("", |(host, _)| host),
        None => authority
            .rsplit_once(':')
            .map_or(authority, |(host, _)| host),
    };
    matches!(host, "127.0.0.1" | "localhost")
}

/// 書く命令に付ける access token。`GLOSSARY_TOKEN` が在ればそれ、無ければ控えの物（切れていれば断る）。
///
/// token は、手元の server にだけ付ける。server との間は TLS の無い `http://` なので、手元でない先に付けると、
/// 承認の token が網に平文で出る。
async fn token(env: &Env, url: &str) -> Result<String, Failure> {
    if !loopback(url) {
        return Err(Failure(format!(
            "server の URL（{}）が手元（http://127.0.0.1・http://localhost）でないので、token を付けない（--url・GLOSSARY_SERVER_URL を見る）",
            plain::line(url)
        )));
    }
    if let Some(token) = env.var("GLOSSARY_TOKEN") {
        return Ok(token);
    }
    let path = store::path(|name| env.var(name)).map_err(Failure)?;
    let Some(session) = store::load(&path).await.map_err(Failure)? else {
        return Err(Failure(
            "サインインしていない（glossary login でサインインする）".to_owned(),
        ));
    };
    if session.expires_at <= env.now {
        return Err(Failure(
            "サインインの期限が切れた（glossary login でサインインし直す）".to_owned(),
        ));
    }
    Ok(session.access_token)
}

fn kind_text(kind: &ProposalKind) -> &'static str {
    match kind {
        ProposalKind::TermCreate => "用語を作る",
        ProposalKind::TermUpdate => "用語を直す",
        ProposalKind::TermDelete => "用語を消す",
        ProposalKind::TermRestore => "用語を戻す",
        ProposalKind::GlossaryUpdate => "用語集を直す",
        _ => "（知らない種類）",
    }
}

fn status_text(status: &ProposalStatus) -> &'static str {
    match status {
        ProposalStatus::Pending => "承認待ち",
        ProposalStatus::Approved => "承認",
        ProposalStatus::Rejected => "却下",
        ProposalStatus::Withdrawn => "取り下げ",
        _ => "（知らない状態）",
    }
}

fn time(at: &DateTime) -> String {
    at.fmt(Format::DateTime).unwrap_or_else(|_| "?".to_owned())
}

/// 提案の的（用語なら FQN、用語集なら名）。
fn target(proposal: &Proposal) -> String {
    plain::line(&match &proposal.term {
        Some(term) => format!("{}.{term}", proposal.glossary),
        None => proposal.glossary.clone(),
    })
}

fn proposal_json(p: &Proposal) -> serde_json::Value {
    let actor = |a: &glossary_server_client::types::Actor| serde_json::json!({"subject": a.subject, "username": a.username, "issuer": a.issuer});
    let decision = |d: &Decision| {
        serde_json::json!({
            "outcome": d.outcome.as_str(),
            "decider": actor(&d.decider),
            "comment": d.comment,
            "resultVersion": d.result_version,
            "resultRevision": d.result_revision,
            "createdAt": time(&d.created_at),
        })
    };
    serde_json::json!({
        "id": p.id,
        "glossary": p.glossary,
        "kind": p.kind.as_str(),
        "term": p.term,
        "baseVersion": p.base_version,
        "baseRevision": p.base_revision,
        "displayName": p.display_name,
        "description": p.description,
        "synonyms": p.synonyms,
        "reason": p.reason,
        "note": p.note,
        "proposer": actor(&p.proposer),
        "createdAt": time(&p.created_at),
        "status": p.status.as_str(),
        "decision": p.decision.as_ref().map(decision),
    })
}

fn pretty(value: &serde_json::Value) -> String {
    let mut text =
        plain::json(&serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string()));
    text.push('\n');
    text
}

/// 字を、頭を下げて並べる（空なら「（空）」）。行分けのほかの制御字などは、見える形に替える。
fn block(out: &mut String, label: &str, text: &str) {
    let _ = writeln!(out, "  {label}:");
    let lines = plain::lines(text);
    if lines.is_empty() {
        let _ = writeln!(out, "    （空）");
    }
    // 終わりの空の行（終わりの行分け）は、見えるように書く（それだけが違う 2 つの字を、見分けられるように）。
    let last = lines.len().saturating_sub(1);
    for (i, line) in lines.iter().enumerate() {
        if i == last && line.is_empty() {
            let _ = writeln!(out, "    （終わりに行分け）");
        } else {
            let _ = writeln!(out, "    {line}");
        }
    }
}

/// 欄の形: 1 行の欄（表示名・別名。行分けも見える形に替える）か、いく行かの欄（説明）。
#[derive(Clone, Copy)]
enum Shape {
    Line,
    Lines,
}

/// 欄 1 つを出す。
fn field(out: &mut String, label: &str, text: &str, shape: Shape) {
    match shape {
        Shape::Lines => block(out, label, text),
        Shape::Line if text.is_empty() => {
            let _ = writeln!(out, "  {label}: （空）");
        }
        Shape::Line => {
            let _ = writeln!(out, "  {label}: {}", plain::line(text));
        }
    }
}

/// 今の文と提案の文を並べる（同じなら「変えない」）。同じかは、替える前の字で比べる。
fn compare(out: &mut String, label: &str, current: Option<&str>, proposed: &str, shape: Shape) {
    match current {
        Some(current) if current == proposed => {
            let _ = writeln!(out, "  {label}: 変えない");
        }
        Some(current) => {
            field(out, &format!("{label}（今）"), current, shape);
            field(out, &format!("{label}（提案）"), proposed, shape);
        }
        None => field(out, label, proposed, shape),
    }
}

fn decision_lines(out: &mut String, proposal: &Proposal) {
    let _ = writeln!(out, "状態: {}", status_text(&proposal.status));
    if let Some(decision) = &proposal.decision {
        let _ = writeln!(
            out,
            "決めた者: {}（{}）",
            plain::line(&decision.decider.username),
            time(&decision.created_at)
        );
        if let Some(version) = &decision.result_version {
            let _ = writeln!(out, "できたバージョン: {}", plain::line(version));
        }
        if let Some(revision) = decision.result_revision {
            let _ = writeln!(out, "できた用語集のバージョン: {revision}");
        }
        if let Some(comment) = &decision.comment {
            let _ = writeln!(out, "添え書き: {}", plain::line(comment));
        }
    }
}

/// 提案 1 つを、今の正本の文と並べて字にする。
async fn show(client: &Client, proposal: &Proposal) -> Result<String, Failure> {
    let mut out = String::new();
    let _ = writeln!(out, "提案 {}", plain::line(&proposal.id));
    let _ = writeln!(out, "種類: {}", kind_text(&proposal.kind));
    let _ = writeln!(out, "的: {}", target(proposal));
    let _ = writeln!(
        out,
        "出した者: {}（{}）",
        plain::line(&proposal.proposer.username),
        time(&proposal.created_at)
    );
    if let Some(note) = &proposal.note {
        let _ = writeln!(out, "名乗り（確かめていない）: {}", plain::line(note));
    }
    let _ = writeln!(out, "訳: {}", plain::line(&proposal.reason));
    decision_lines(&mut out, proposal);

    let pending = proposal.status == ProposalStatus::Pending;
    // 今の正本（承認待ちの提案だけ。決めの済んだ提案では、今の文は提案の後の物なので並べない）。
    let term = match (&proposal.term, pending) {
        (Some(term), true) => client
            .get_term()
            .glossary(&proposal.glossary)
            .term(term)
            .send()
            .await
            .map(|o| Some(o.term))
            .or_else(|e| {
                // 用語が無い（作る提案）なら、並べる今の文は無い。
                if e.as_service_error().is_some_and(|s| s.is_not_found()) {
                    Ok(None)
                } else {
                    Err(sdk("show", e))
                }
            })?,
        _ => None,
    };
    if pending {
        let current = term.as_ref().map(|t| t.version.as_str());
        match (&proposal.base_version, current) {
            (Some(base), Some(current)) if base != current => {
                let _ = writeln!(
                    out,
                    "⚠ もとにしたバージョン {} は、今のバージョン {} と違う（このままでは承認できない。却下するか、出した者が出し直す）",
                    plain::line(base),
                    plain::line(current)
                );
            }
            (Some(base), _) => {
                let _ = writeln!(out, "もとにしたバージョン: {}", plain::line(base));
            }
            _ => {}
        }
    }
    match proposal.kind {
        ProposalKind::TermCreate | ProposalKind::TermUpdate => {
            let _ = writeln!(out, "中身:");
            let synonyms = |list: &[String]| list.join("、");
            compare(
                &mut out,
                "表示名",
                term.as_ref().map(|t| t.display_name.as_str()),
                proposal.display_name.as_deref().unwrap_or_default(),
                Shape::Line,
            );
            compare(
                &mut out,
                "別名",
                term.as_ref().map(|t| synonyms(&t.synonyms)).as_deref(),
                &synonyms(proposal.synonyms.as_deref().unwrap_or_default()),
                Shape::Line,
            );
            compare(
                &mut out,
                "説明",
                term.as_ref().map(|t| t.description.as_str()),
                proposal.description.as_deref().unwrap_or_default(),
                Shape::Lines,
            );
        }
        ProposalKind::TermDelete | ProposalKind::TermRestore => {
            if let Some(term) = &term {
                let _ = writeln!(out, "今の文:");
                field(&mut out, "表示名", &term.display_name, Shape::Line);
                field(&mut out, "説明", &term.description, Shape::Lines);
            }
        }
        ProposalKind::GlossaryUpdate => {
            let current = if pending {
                Some(
                    client
                        .get_glossary()
                        .glossary(&proposal.glossary)
                        .send()
                        .await
                        .map_err(|e| sdk("show", e))?
                        .glossary,
                )
            } else {
                None
            };
            if let (Some(base), Some(current)) = (proposal.base_revision, &current)
                && base != current.revision
            {
                let _ = writeln!(
                    out,
                    "⚠ もとにした用語集のバージョン {base} は、今のバージョン {} と違う（このままでは承認できない）",
                    current.revision
                );
            }
            let _ = writeln!(out, "中身:");
            compare(
                &mut out,
                "表示名",
                current.as_ref().map(|g| g.display_name.as_str()),
                proposal.display_name.as_deref().unwrap_or_default(),
                Shape::Line,
            );
            compare(
                &mut out,
                "説明",
                current.as_ref().map(|g| g.description.as_str()),
                proposal.description.as_deref().unwrap_or_default(),
                Shape::Lines,
            );
        }
        _ => {}
    }
    Ok(out)
}

/// 打った命令を流し、人に見せる字を返す。
pub async fn run(cli: Cli, env: &Env) -> Result<String, Failure> {
    let url = cli
        .url
        .or_else(|| env.var("GLOSSARY_SERVER_URL"))
        .unwrap_or_else(|| DEFAULT_URL.to_owned());
    match cli.command {
        Command::Login {
            issuer,
            client_id,
            port,
            no_browser,
            wait,
        } => {
            let need = |flag: Option<String>, name: &str, option: &str| {
                flag.or_else(|| env.var(name)).ok_or_else(|| {
                    Failure(format!(
                        "login: {option} か、環境変数 {name} で渡す（値は、用語集の管理者に聞く）"
                    ))
                })
            };
            let port = match port {
                Some(port) => port,
                None => match env.var("GLOSSARY_LOGIN_PORT") {
                    Some(text) => text.parse().map_err(|_| {
                        Failure(format!(
                            "login: GLOSSARY_LOGIN_PORT が口の番号でない: {text}"
                        ))
                    })?,
                    None => login::DEFAULT_PORT,
                },
            };
            let options = login::Options {
                issuer: need(issuer, "GLOSSARY_IDP_ISSUER", "--issuer")?,
                client_id: need(client_id, "GLOSSARY_IDP_CLIENT_ID", "--client-id")?,
                port,
                wait: Duration::from_secs(wait),
            };
            let path = store::path(|name| env.var(name)).map_err(Failure)?;
            let skip = |_: &str| Ok(());
            let open: &(dyn Fn(&str) -> Result<(), String> + Send + Sync) =
                if no_browser { &skip } else { &*env.browser };
            let tokens = login::login(&options, &*env.say, open)
                .await
                .map_err(|e| Failure(format!("login: {e}")))?;
            let expires_at = env.now.saturating_add(tokens.expires_in);
            let session = store::Session {
                issuer: options.issuer.trim_end_matches('/').to_owned(),
                client_id: options.client_id,
                access_token: tokens.access_token,
                expires_at,
            };
            store::save(&path, &session)
                .await
                .map_err(|e| Failure(format!("login: {e}")))?;
            Ok(format!(
                "サインインした（期限: {}）\n控え: {}\nglossary whoami で、利用者とできる事を確かめる\n",
                time(&DateTime::from_secs(
                    i64::try_from(expires_at).unwrap_or(i64::MAX)
                )),
                path.display()
            ))
        }
        Command::Logout => {
            let path = store::path(|name| env.var(name)).map_err(Failure)?;
            Ok(if store::remove(&path).await.map_err(Failure)? {
                format!("サインインの控えを消した: {}\n", path.display())
            } else {
                "サインインの控えは無い\n".to_owned()
            })
        }
        Command::Whoami { json } => {
            let client = client(&url, Some(&token(env, &url).await?));
            let me = client
                .get_caller()
                .send()
                .await
                .map_err(|e| sdk("whoami", e))?;
            if json {
                let glossaries: Vec<_> = me
                    .glossaries
                    .iter()
                    .map(|g| {
                        serde_json::json!({
                            "glossary": g.glossary,
                            "canPropose": g.can_propose,
                            "canApprove": g.can_approve,
                        })
                    })
                    .collect();
                return Ok(pretty(&serde_json::json!({
                    "subject": me.subject,
                    "username": me.username,
                    "issuer": me.issuer,
                    "glossaries": glossaries,
                })));
            }
            let mut out = format!(
                "{}（{}）\n発行元: {}\n",
                plain::line(&me.username),
                plain::line(&me.subject),
                plain::line(&me.issuer)
            );
            for g in &me.glossaries {
                let can = match (g.can_propose, g.can_approve) {
                    (true, true) => "提案・承認",
                    (true, false) => "提案",
                    (false, true) => "承認",
                    (false, false) => "読むだけ",
                };
                let _ = writeln!(out, "  {}: {can}", plain::line(&g.glossary));
            }
            Ok(out)
        }
        Command::Proposals {
            glossary,
            term,
            status,
            json,
        } => {
            let client = client(&url, None);
            let mut proposals = Vec::new();
            let mut next = None;
            loop {
                let page = client
                    .list_proposals()
                    .set_glossary(glossary.clone())
                    .set_term(term.clone())
                    .set_status(status.status())
                    .set_next_token(next)
                    .send()
                    .await
                    .map_err(|e| sdk("proposals", e))?;
                proposals.extend(page.proposals);
                next = page.next_token;
                if next.is_none() {
                    break;
                }
            }
            if json {
                let list: Vec<_> = proposals.iter().map(proposal_json).collect();
                return Ok(pretty(&serde_json::Value::from(list)));
            }
            if proposals.is_empty() {
                return Ok("提案は無い\n".to_owned());
            }
            let mut out = String::new();
            for p in &proposals {
                let _ = writeln!(
                    out,
                    "{}  {}  {}  {}  {}  {}",
                    plain::line(&p.id),
                    status_text(&p.status),
                    kind_text(&p.kind),
                    target(p),
                    plain::line(&p.proposer.username),
                    time(&p.created_at)
                );
                let _ = writeln!(out, "    訳: {}", plain::line(&p.reason));
            }
            Ok(out)
        }
        Command::Show { id, json } => {
            let client = client(&url, None);
            let proposal = client
                .get_proposal()
                .id(&id)
                .send()
                .await
                .map_err(|e| sdk("show", e))?
                .proposal;
            if json {
                return Ok(pretty(&proposal_json(&proposal)));
            }
            show(&client, &proposal).await
        }
        Command::Approve { id, comment } => {
            let client = client(&url, Some(&token(env, &url).await?));
            let proposal = client
                .approve_proposal()
                .id(&id)
                .set_comment(comment)
                .send()
                .await
                .map_err(|e| sdk("approve", e))?
                .proposal;
            let mut out = format!(
                "承認した: {}（{}）\n",
                plain::line(&proposal.id),
                target(&proposal)
            );
            decision_lines(&mut out, &proposal);
            Ok(out)
        }
        Command::Reject { id, comment } => {
            let client = client(&url, Some(&token(env, &url).await?));
            let proposal = client
                .reject_proposal()
                .id(&id)
                .set_comment(comment)
                .send()
                .await
                .map_err(|e| sdk("reject", e))?
                .proposal;
            let mut out = format!(
                "却下した: {}（{}）\n",
                plain::line(&proposal.id),
                target(&proposal)
            );
            decision_lines(&mut out, &proposal);
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 手元の_url_だけを_手元と見る() {
        for url in [
            "http://127.0.0.1:8815",
            "http://127.0.0.1",
            "http://localhost:8815/",
        ] {
            assert!(loopback(url), "{url}");
        }
        for url in [
            "https://127.0.0.1:8815",
            "http://example.com",
            "http://[::1]:8815",
            "http://127.0.0.1.example.com:8815",
            "http://127.0.0.1@example.com",
            "http://example.com/127.0.0.1",
            "http://localhost.example.com",
            "127.0.0.1:8815",
            "",
        ] {
            assert!(!loopback(url), "{url}");
        }
    }
}
