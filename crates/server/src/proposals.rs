//! 提案と決め（承認・却下・取り下げ）。正本（用語のバージョン・用語集のバージョン）を替えるのは、承認だけ。
//!
//! - 書く操作は、token を確かめ、その用語集の権限を操作のたびに門（[`crate::gate`]）に訊いてから書く。
//!   判定できなければ何も書かない。権限を訊く間は、書く接続を握らない。
//! - 提案を今の正本に当てられるか（もとにしたバージョンの照らし）は、出す時と承認の時の 2 度、同じ決まり
//!   （[`glossary_core::proposal`]）で見る。承認は、照らしと書き込みを 1 つの transaction でする。
//! - 表は足すだけ: 提案は `proposals` に 1 行、決めは `decisions` に 1 行（提案 1 つに 1 つまで）、承認でできたバージョンは
//!   `term_revisions`・`glossary_revisions` に 1 行。
//! - id は呼ぶ側が決める。同じ要求の送り直しは、初めの結果を返す（2 重に書かない）。
use std::sync::Arc;

use glossary_core::name::TermName;
use glossary_core::proposal::{
    Fields, Kind, Person, TermState, next_revision, next_term, same_person, same_subject,
};
use glossary_core::version::Version;
use glossary_server_sdk::error::{
    ApproveProposalError, GetProposalError, ListProposalsError, PutProposalError,
    RejectProposalError, WithdrawProposalError,
};
use glossary_server_sdk::input::{
    ApproveProposalInput, GetProposalInput, ListProposalsInput, PutProposalInput,
    RejectProposalInput, WithdrawProposalInput,
};
use glossary_server_sdk::model::{Actor, Decision, Proposal, ProposalKind, ProposalStatus};
use glossary_server_sdk::output::{
    ApproveProposalOutput, GetProposalOutput, ListProposalsOutput, PutProposalOutput,
    RejectProposalOutput, WithdrawProposalOutput,
};
use glossary_server_sdk::server::Extension;
use sqlx::{Sqlite, SqliteConnection, Transaction};

use crate::db::{Db, now};
use crate::errors::Failure;
use crate::gate::{Bearer, Gate};
use crate::glossaries::require;
use crate::page;

/// 出した者が承認もできる時の知らせ。
const NOTICE: &str = "この用語集の承認もできる主体ですが、自分の出した提案は自分では承認できません。ほかの承認者が承認します";

/// 提案と、その決め（在れば）の列。
macro_rules! select {
    () => {
        "select p.id, p.glossary, p.kind, p.term, p.base_version, p.display_name, p.description, \
                p.synonyms, p.reason, p.proposer_subject, p.proposer_username, p.proposer_issuer, \
                p.proposer_note, p.created_at, d.outcome, d.decider_subject, d.decider_username, \
                d.decider_issuer, d.comment, d.result_version, d.created_at as decided_at \
         from proposals p left join decisions d on d.proposal = p.id"
    };
}

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    glossary: String,
    kind: String,
    term: Option<String>,
    base_version: Option<i64>,
    display_name: Option<String>,
    description: Option<String>,
    synonyms: Option<String>,
    reason: String,
    proposer_subject: String,
    proposer_username: String,
    proposer_issuer: String,
    proposer_note: Option<String>,
    created_at: String,
    outcome: Option<String>,
    decider_subject: Option<String>,
    decider_username: Option<String>,
    decider_issuer: Option<String>,
    comment: Option<String>,
    result_version: Option<i64>,
    decided_at: Option<String>,
}

/// 提案の中身（正本に当てる物）。出す時は要求から、承認の時は保存した行から作る。
#[derive(Debug, PartialEq, Eq)]
struct Draft {
    kind: Kind,
    term: Option<String>,
    /// もとにしたバージョン（用語は 10 倍の整数のバージョン、用語集はバージョンの番号）。
    base: Option<i64>,
    display_name: Option<String>,
    description: Option<String>,
    /// JSON の配列の字。
    synonyms: Option<String>,
}

fn sdk_kind(kind: Kind) -> ProposalKind {
    match kind {
        Kind::TermCreate => ProposalKind::TermCreate,
        Kind::TermUpdate => ProposalKind::TermUpdate,
        Kind::TermDelete => ProposalKind::TermDelete,
        Kind::TermRestore => ProposalKind::TermRestore,
        Kind::GlossaryUpdate => ProposalKind::GlossaryUpdate,
    }
}

fn core_kind(kind: &ProposalKind) -> Kind {
    match kind {
        ProposalKind::TermCreate => Kind::TermCreate,
        ProposalKind::TermUpdate => Kind::TermUpdate,
        ProposalKind::TermDelete => Kind::TermDelete,
        ProposalKind::TermRestore => Kind::TermRestore,
        ProposalKind::GlossaryUpdate => Kind::GlossaryUpdate,
    }
}

/// 保存した行に、在るはずの欄が無い（作りの誤りか、壊れた DB）。
fn broken(operation: &str, id: &str, what: &str) -> Failure {
    Failure::internal(operation, &format!("提案 {id} の {what} を読めない"))
}

impl Row {
    fn kind(&self, operation: &str) -> Result<Kind, Failure> {
        Kind::parse(&self.kind).ok_or_else(|| broken(operation, &self.id, "種類"))
    }

    fn draft(&self, operation: &str) -> Result<Draft, Failure> {
        Ok(Draft {
            kind: self.kind(operation)?,
            term: self.term.clone(),
            base: self.base_version,
            display_name: self.display_name.clone(),
            description: self.description.clone(),
            synonyms: self.synonyms.clone(),
        })
    }

    fn proposer(&self) -> Person<'_> {
        Person {
            subject: &self.proposer_subject,
            username: &self.proposer_username,
            issuer: &self.proposer_issuer,
        }
    }

    /// 決めた者が、その主体か。
    fn decided_by(&self, who: Person<'_>) -> bool {
        match (&self.decider_subject, &self.decider_issuer) {
            (Some(subject), Some(issuer)) => same_subject(
                Person {
                    subject,
                    issuer,
                    username: "",
                },
                who,
            ),
            _ => false,
        }
    }

    fn proposal(self, operation: &str) -> Result<Proposal, Failure> {
        let kind = self.kind(operation)?;
        // バージョンの欄は、用語の提案なら用語のバージョン、用語集の提案ならバージョンの番号。
        let split = |value: Option<i64>| -> Result<(Option<String>, Option<i32>), Failure> {
            Ok(match value {
                None => (None, None),
                Some(revision) if kind.is_glossary() => {
                    (None, Some(page::number(operation, revision)?))
                }
                Some(tenths) => (Some(page::version(operation, tenths)?.to_string()), None),
            })
        };
        let (base_version, base_revision) = split(self.base_version)?;
        let decision = match self.outcome.as_deref() {
            None => None,
            Some(outcome) => {
                let status = match outcome {
                    "approved" => ProposalStatus::Approved,
                    "rejected" => ProposalStatus::Rejected,
                    "withdrawn" => ProposalStatus::Withdrawn,
                    _ => return Err(broken(operation, &self.id, "決め")),
                };
                let (Some(subject), Some(username), Some(issuer), Some(at)) = (
                    self.decider_subject,
                    self.decider_username,
                    self.decider_issuer,
                    self.decided_at,
                ) else {
                    return Err(broken(operation, &self.id, "決めた者"));
                };
                let (result_version, result_revision) = split(self.result_version)?;
                Some(Decision {
                    outcome: status,
                    decider: Actor {
                        subject,
                        username,
                        issuer,
                    },
                    comment: self.comment,
                    result_version,
                    result_revision,
                    created_at: page::time(operation, &at)?,
                })
            }
        };
        Ok(Proposal {
            glossary: self.glossary,
            kind: sdk_kind(kind),
            term: self.term,
            base_version,
            base_revision,
            display_name: self.display_name,
            description: self.description,
            synonyms: self
                .synonyms
                .as_deref()
                .map(|json| page::synonyms(operation, json))
                .transpose()?,
            reason: self.reason,
            note: self.proposer_note,
            id: self.id,
            proposer: Actor {
                subject: self.proposer_subject,
                username: self.proposer_username,
                issuer: self.proposer_issuer,
            },
            created_at: page::time(operation, &self.created_at)?,
            status: decision
                .as_ref()
                .map_or(ProposalStatus::Pending, |decision| decision.outcome),
            decision,
        })
    }
}

fn missing(id: &str) -> Failure {
    Failure::not_found(format!("提案 {id} は在りません"))
}

async fn load(
    conn: &mut SqliteConnection,
    operation: &str,
    id: &str,
) -> Result<Option<Row>, Failure> {
    sqlx::query_as::<_, Row>(concat!(select!(), " where p.id = ?1"))
        .bind(id)
        .fetch_optional(conn)
        .await
        .map_err(|e| Failure::db(operation, e))
}

/// 読む接続で、提案 1 つを読む。
async fn find(db: &Db, operation: &str, id: &str) -> Result<Row, Failure> {
    let mut conn = db
        .read()
        .acquire()
        .await
        .map_err(|e| Failure::db(operation, e))?;
    load(&mut conn, operation, id)
        .await?
        .ok_or_else(|| missing(id))
}

/// 書く transaction を始める。読んでから書くので、始めに書く鍵を取る（読んだ後に、ほかの process の書き込みに割り込まれない）。
async fn begin(db: &Db, operation: &str) -> Result<Transaction<'static, Sqlite>, Failure> {
    db.write()
        .begin_with("begin immediate")
        .await
        .map_err(|e| Failure::db(operation, e))
}

/// `nextToken` の中身: 前のページの最後の提案の、出した時刻と id。
fn mark(token: &str) -> Option<(String, String)> {
    let (at, id) = token.split_once('~')?;
    let id_ok = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    (at.len() == 24 && at.is_ascii() && id_ok).then(|| (at.to_owned(), id.to_owned()))
}

pub async fn list_proposals(
    db: Arc<Db>,
    input: ListProposalsInput,
) -> Result<ListProposalsOutput, ListProposalsError> {
    const OP: &str = "ListProposals";
    if input.term.is_some() && input.glossary.is_none() {
        return Err(Failure::invalid("term は glossary と一緒に書きます").into());
    }
    let before = page::token(input.next_token.as_deref(), mark)?;
    let (before_at, before_id) = before.unzip();
    let size = page::size(input.max_results);
    // 新しい順（同じ時刻の中は id の大きい順）。印は、その並びの続きを指す。
    let mut rows = sqlx::query_as::<_, Row>(concat!(
        select!(),
        " where (?1 is null or p.glossary = ?1) \
            and (?2 is null or p.term = ?2) \
            and (?3 is null or coalesce(d.outcome, 'pending') = ?3) \
            and (?4 is null or p.created_at < ?4 or (p.created_at = ?4 and p.id < ?5)) \
          order by p.created_at desc, p.id desc limit ?6"
    ))
    .bind(&input.glossary)
    .bind(&input.term)
    .bind(input.status.as_ref().map(ProposalStatus::as_str))
    .bind(before_at)
    .bind(before_id)
    .bind(size + 1)
    .fetch_all(db.read())
    .await
    .map_err(|e| Failure::db(OP, e))?;
    let next_token = page::cut(&mut rows, size, |row| {
        format!("{}~{}", row.created_at, row.id)
    });
    let proposals = rows
        .into_iter()
        .map(|row| row.proposal(OP))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ListProposalsOutput {
        proposals,
        next_token,
    })
}

pub async fn get_proposal(
    db: Arc<Db>,
    input: GetProposalInput,
) -> Result<GetProposalOutput, GetProposalError> {
    const OP: &str = "GetProposal";
    Ok(GetProposalOutput {
        proposal: find(&db, OP, &input.id).await?.proposal(OP)?,
    })
}

impl Draft {
    /// 要求から読む。種類ごとの欄の決まりに合わなければ 400。
    fn read(input: &PutProposalInput) -> Result<Self, Failure> {
        let kind = core_kind(&input.kind);
        kind.check_fields(Fields {
            term: input.term.is_some(),
            base_version: input.base_version.is_some(),
            base_revision: input.base_revision.is_some(),
            display_name: input.display_name.is_some(),
            description: input.description.is_some(),
            synonyms: input.synonyms.is_some(),
        })
        .map_err(|e| Failure::invalid(format!("{kind} の提案では、{e}")))?;
        if let Some(term) = &input.term
            && TermName::parse(term).is_none()
        {
            return Err(Failure::invalid(format!(
                "term {term} が用語の名の形でありません"
            )));
        }
        // 人の書く字に、読む人の見る字を違える字を受けない。
        for (field, text) in [("displayName", &input.display_name), ("note", &input.note)] {
            if let Some(text) = text {
                Failure::line(field, text)?;
            }
        }
        Failure::line("reason", &input.reason)?;
        for synonym in input.synonyms.iter().flatten() {
            Failure::line("synonyms", synonym)?;
        }
        if let Some(description) = &input.description {
            Failure::lines("description", description)?;
        }
        let base = match (&input.base_version, input.base_revision) {
            (Some(text), _) => Some(i64::from(
                Version::parse(text)
                    .ok_or_else(|| {
                        Failure::invalid(format!("baseVersion {text} をバージョンとして読めません"))
                    })?
                    .tenths(),
            )),
            (None, revision) => revision.map(i64::from),
        };
        // 字の並びは、必ず JSON にできる。作る提案で別名を書かなければ、空の並び。
        let synonyms = match (&input.synonyms, kind) {
            (Some(list), _) => Some(serde_json::Value::from(list.clone()).to_string()),
            (None, Kind::TermCreate) => Some("[]".to_owned()),
            (None, _) => None,
        };
        Ok(Draft {
            kind,
            term: input.term.clone(),
            base,
            display_name: input.display_name.clone(),
            description: input.description.clone(),
            synonyms,
        })
    }
}

/// 提案を今の正本に当てた結果（承認で足す 1 行）。
enum Applied {
    Term {
        name: String,
        version: Version,
        display_name: String,
        description: String,
        synonyms: String,
        deleted: bool,
    },
    Glossary {
        revision: u32,
        display_name: String,
        description: String,
    },
}

#[derive(sqlx::FromRow)]
struct TermRow {
    version: i64,
    display_name: String,
    description: String,
    synonyms: String,
    deleted: bool,
}

#[derive(sqlx::FromRow)]
struct GlossaryRow {
    revision: i64,
    display_name: String,
    description: String,
}

/// 今の文と同じ提案は受けない（中身の替わらないバージョンを作らない）。
const UNCHANGED: &str = "今の文と同じです（直す所がありません）";

/// 提案を、今の正本に当てる（書かない）。当てられなければ 409。出す時と承認の時に、同じ決まりで見る。
async fn apply(
    conn: &mut SqliteConnection,
    operation: &str,
    id: &str,
    glossary: &str,
    draft: &Draft,
) -> Result<Applied, Failure> {
    // 種類ごとに在るはずの欄（出す時に確かめてから保存してある）。
    let need = |value: &Option<String>, what: &str| {
        value.clone().ok_or_else(|| broken(operation, id, what))
    };
    if draft.kind.is_glossary() {
        let current = sqlx::query_as::<_, GlossaryRow>(
            "select revision, display_name, description from glossary_revisions \
             where glossary = ?1 order by revision desc limit 1",
        )
        .bind(glossary)
        .fetch_optional(&mut *conn)
        .await
        .map_err(|e| Failure::db(operation, e))?
        .ok_or_else(|| Failure::not_found(format!("用語集 {glossary} は在りません")))?;
        let revision =
            |value: i64, what: &str| u32::try_from(value).map_err(|_| broken(operation, id, what));
        let base = revision(
            draft
                .base
                .ok_or_else(|| broken(operation, id, "もとにしたバージョン"))?,
            "もとにしたバージョン",
        )?;
        let next = next_revision(base, revision(current.revision, "用語集のバージョン")?)
            .map_err(|stale| Failure::conflict(format!("用語集 {glossary}: {stale}")))?;
        let display_name = need(&draft.display_name, "表示名")?;
        let description = need(&draft.description, "説明")?;
        if display_name == current.display_name && description == current.description {
            return Err(Failure::conflict(format!("用語集 {glossary}: {UNCHANGED}")));
        }
        return Ok(Applied::Glossary {
            revision: next,
            display_name,
            description,
        });
    }

    let name = need(&draft.term, "用語の名")?;
    let current = sqlx::query_as::<_, TermRow>(
        "select version, display_name, description, synonyms, deleted from term_revisions \
         where glossary = ?1 and name = ?2 order by version desc limit 1",
    )
    .bind(glossary)
    .bind(&name)
    .fetch_optional(&mut *conn)
    .await
    .map_err(|e| Failure::db(operation, e))?;
    let state = current
        .as_ref()
        .map(|row| {
            Ok::<_, Failure>(TermState {
                version: page::version(operation, row.version)?,
                deleted: row.deleted,
            })
        })
        .transpose()?;
    let base = draft
        .base
        .map(|tenths| page::version(operation, tenths))
        .transpose()?;
    let (version, deleted) = next_term(draft.kind, base, state)
        .map_err(|stale| Failure::conflict(format!("{glossary}.{name}: {stale}")))?;
    let (display_name, description, synonyms) = match (draft.kind, current) {
        // 消す・戻す提案は、文を替えない（消したバージョンも、消す前の文を持つ。戻すと、その文で戻る）。
        (Kind::TermDelete | Kind::TermRestore, Some(current)) => {
            (current.display_name, current.description, current.synonyms)
        }
        (Kind::TermCreate | Kind::TermUpdate, current) => {
            let new = (
                need(&draft.display_name, "表示名")?,
                need(&draft.description, "説明")?,
                need(&draft.synonyms, "別名")?,
            );
            if current.is_some_and(|c| (c.display_name, c.description, c.synonyms) == new) {
                return Err(Failure::conflict(format!("{glossary}.{name}: {UNCHANGED}")));
            }
            new
        }
        _ => return Err(broken(operation, id, "当てる先")),
    };
    Ok(Applied::Term {
        name,
        version,
        display_name,
        description,
        synonyms,
        deleted,
    })
}

/// 承認でできたバージョンを、正本に足す。できたバージョン（用語は 10 倍の整数のバージョン、用語集はバージョンの番号）を返す。
async fn record(
    conn: &mut SqliteConnection,
    operation: &str,
    id: &str,
    glossary: &str,
    applied: Applied,
    decider: &str,
    at: &str,
) -> Result<i64, Failure> {
    let (query, result) = match applied {
        Applied::Term {
            name,
            version,
            display_name,
            description,
            synonyms,
            deleted,
        } => (
            sqlx::query(
                "insert into term_revisions \
                 (glossary, name, version, display_name, description, synonyms, deleted, \
                  source, proposal, decided_by, created_at) \
                 values (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'proposal', ?8, ?9, ?10)",
            )
            .bind(glossary)
            .bind(name)
            .bind(version.tenths())
            .bind(display_name)
            .bind(description)
            .bind(synonyms)
            .bind(deleted),
            i64::from(version.tenths()),
        ),
        Applied::Glossary {
            revision,
            display_name,
            description,
        } => (
            sqlx::query(
                "insert into glossary_revisions \
                 (glossary, revision, display_name, description, source, proposal, decided_by, \
                  created_at) \
                 values (?1, ?2, ?3, ?4, 'proposal', ?5, ?6, ?7)",
            )
            .bind(glossary)
            .bind(revision)
            .bind(display_name)
            .bind(description),
            i64::from(revision),
        ),
    };
    query
        .bind(id)
        .bind(decider)
        .bind(at)
        .execute(conn)
        .await
        .map_err(|e| Failure::db(operation, e))?;
    Ok(result)
}

/// 提案を出す。
pub async fn put_proposal(
    db: Arc<Db>,
    gate: Arc<Gate>,
    input: PutProposalInput,
    Extension(bearer): Extension<Bearer>,
) -> Result<PutProposalOutput, PutProposalError> {
    const OP: &str = "PutProposal";
    let caller = gate.caller(&bearer).await?;
    let draft = Draft::read(&input)?;
    {
        let mut conn = db.read().acquire().await.map_err(|e| Failure::db(OP, e))?;
        require(&mut conn, OP, &input.glossary).await?;
    }
    let ability = gate.ability(&caller, &input.glossary).await?;
    if !ability.can_propose {
        return Err(Failure::forbidden(format!(
            "用語集 {} に提案を出す権限がありません",
            input.glossary
        ))
        .into());
    }
    let subject = caller.subject();
    let mut tx = begin(&db, OP).await?;
    let row = match load(&mut tx, OP, &input.id).await? {
        // 同じ id の同じ提案の送り直しは、初めの提案を返す（決めが在っても）。
        Some(row) => {
            let same = row.glossary == input.glossary
                && row.draft(OP)? == draft
                && row.reason == input.reason
                && row.proposer_note == input.note
                && row.proposer_subject == subject
                && row.proposer_issuer == caller.issuer;
            if !same {
                return Err(Failure::conflict(format!(
                    "id {} の別の提案が、もう在ります（id は提案ごとに替えます）",
                    input.id
                ))
                .into());
            }
            row
        }
        None => {
            apply(&mut tx, OP, &input.id, &input.glossary, &draft).await?;
            sqlx::query(
                "insert into proposals \
                 (id, glossary, kind, term, base_version, display_name, description, synonyms, \
                  reason, proposer_subject, proposer_username, proposer_issuer, proposer_note, \
                  created_at) \
                 values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            )
            .bind(&input.id)
            .bind(&input.glossary)
            .bind(draft.kind.as_str())
            .bind(&draft.term)
            .bind(draft.base)
            .bind(&draft.display_name)
            .bind(&draft.description)
            .bind(&draft.synonyms)
            .bind(&input.reason)
            .bind(&subject)
            .bind(&caller.username)
            .bind(&caller.issuer)
            .bind(&input.note)
            .bind(now())
            .execute(&mut *tx)
            .await
            .map_err(|e| Failure::db(OP, e))?;
            let row = load(&mut tx, OP, &input.id)
                .await?
                .ok_or_else(|| broken(OP, &input.id, "書いた行"))?;
            tx.commit().await.map_err(|e| Failure::db(OP, e))?;
            tracing::info!(
                operation = OP,
                id = input.id,
                glossary = input.glossary,
                kind = draft.kind.as_str(),
                subject,
                username = caller.username,
                "proposal put"
            );
            row
        }
    };
    Ok(PutProposalOutput {
        proposal: row.proposal(OP)?,
        notice: ability.can_approve.then(|| NOTICE.to_owned()),
    })
}

/// 決めの種類。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Approve,
    Reject,
    Withdraw,
}

impl Verdict {
    fn operation(self) -> &'static str {
        match self {
            Verdict::Approve => "ApproveProposal",
            Verdict::Reject => "RejectProposal",
            Verdict::Withdraw => "WithdrawProposal",
        }
    }

    /// 保存する字。
    fn outcome(self) -> &'static str {
        match self {
            Verdict::Approve => "approved",
            Verdict::Reject => "rejected",
            Verdict::Withdraw => "withdrawn",
        }
    }
}

/// 決めの字を、断りの文の言葉にする。
fn decided(outcome: &str) -> &'static str {
    match outcome {
        "approved" => "承認されています",
        "rejected" => "却下されています",
        "withdrawn" => "取り下げられています",
        _ => "決めが在ります",
    }
}

/// 提案に決めを付ける（承認なら、正本にバージョンを足す）。
async fn decide(
    db: &Db,
    gate: &Gate,
    bearer: &Bearer,
    id: &str,
    comment: Option<&str>,
    verdict: Verdict,
) -> Result<Proposal, Failure> {
    let op = verdict.operation();
    let caller = gate.caller(bearer).await?;
    if let Some(comment) = comment {
        Failure::line("comment", comment)?;
    }
    let found = find(db, op, id).await?;
    let ability = gate.ability(&caller, &found.glossary).await?;
    let subject = caller.subject();
    let me = Person {
        subject: &subject,
        username: &caller.username,
        issuer: &caller.issuer,
    };
    // 断る側（自分の提案の承認）は名でも照らし、許す側（取り下げ）は主体だけで照らす。
    let mine = same_person(found.proposer(), me);
    let own = same_subject(found.proposer(), me);
    let glossary = &found.glossary;
    match verdict {
        Verdict::Withdraw if !ability.can_propose => {
            return Err(Failure::forbidden(format!(
                "用語集 {glossary} に提案を出す権限がありません"
            )));
        }
        Verdict::Withdraw if !own => {
            return Err(Failure::forbidden(
                "提案を取り下げられるのは、出した者（同じ発行元の同じ主体）だけです",
            ));
        }
        Verdict::Approve | Verdict::Reject if !ability.can_approve => {
            return Err(Failure::forbidden(format!(
                "用語集 {glossary} の提案を承認・却下する権限がありません"
            )));
        }
        // 権限を持つ者どうしでも、出した者は承認できない（発行元と主体が替わっても、利用者の名が同じなら断る）。
        Verdict::Approve if mine => {
            return Err(Failure::forbidden(
                "自分の出した提案は承認できません（ほかの承認者が承認します）",
            ));
        }
        _ => {}
    }

    let mut tx = begin(db, op).await?;
    let row = load(&mut tx, op, id).await?.ok_or_else(|| missing(id))?;
    if let Some(outcome) = row.outcome.as_deref() {
        // 同じ者の同じ決めの送り直しは、初めの結果を返す。
        return if outcome == verdict.outcome() && row.decided_by(me) {
            row.proposal(op)
        } else {
            Err(Failure::conflict(format!(
                "提案 {id} は、もう{}",
                decided(outcome)
            )))
        };
    }
    let at = now();
    let result = if verdict == Verdict::Approve {
        let applied = apply(&mut tx, op, id, &row.glossary, &row.draft(op)?).await?;
        Some(record(&mut tx, op, id, &row.glossary, applied, &subject, &at).await?)
    } else {
        None
    };
    sqlx::query(
        "insert into decisions \
         (proposal, outcome, decider_subject, decider_username, decider_issuer, comment, \
          result_version, created_at) \
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )
    .bind(id)
    .bind(verdict.outcome())
    .bind(&subject)
    .bind(&caller.username)
    .bind(&caller.issuer)
    .bind(comment)
    .bind(result)
    .bind(&at)
    .execute(&mut *tx)
    .await
    .map_err(|e| Failure::db(op, e))?;
    let row = load(&mut tx, op, id)
        .await?
        .ok_or_else(|| broken(op, id, "書いた行"))?;
    tx.commit().await.map_err(|e| Failure::db(op, e))?;
    tracing::info!(
        operation = op,
        id,
        glossary = row.glossary,
        outcome = verdict.outcome(),
        subject,
        username = caller.username,
        "proposal decided"
    );
    row.proposal(op)
}

pub async fn withdraw_proposal(
    db: Arc<Db>,
    gate: Arc<Gate>,
    input: WithdrawProposalInput,
    Extension(bearer): Extension<Bearer>,
) -> Result<WithdrawProposalOutput, WithdrawProposalError> {
    let comment = input.comment.as_deref();
    let proposal = decide(&db, &gate, &bearer, &input.id, comment, Verdict::Withdraw).await?;
    Ok(WithdrawProposalOutput { proposal })
}

pub async fn approve_proposal(
    db: Arc<Db>,
    gate: Arc<Gate>,
    input: ApproveProposalInput,
    Extension(bearer): Extension<Bearer>,
) -> Result<ApproveProposalOutput, ApproveProposalError> {
    let comment = input.comment.as_deref();
    let proposal = decide(&db, &gate, &bearer, &input.id, comment, Verdict::Approve).await?;
    Ok(ApproveProposalOutput { proposal })
}

pub async fn reject_proposal(
    db: Arc<Db>,
    gate: Arc<Gate>,
    input: RejectProposalInput,
    Extension(bearer): Extension<Bearer>,
) -> Result<RejectProposalOutput, RejectProposalError> {
    let comment = input.comment.as_deref();
    let proposal = decide(&db, &gate, &bearer, &input.id, comment, Verdict::Reject).await?;
    Ok(RejectProposalOutput { proposal })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ページの印は_時刻と_id_の形だけを受ける() {
        assert_eq!(
            mark("2027-01-01T00:00:00.000Z~proposal-0001"),
            Some((
                "2027-01-01T00:00:00.000Z".to_owned(),
                "proposal-0001".to_owned()
            ))
        );
        for bad in [
            "",
            "~",
            "2027-01-01T00:00:00.000Z",
            "2027-01-01T00:00:00.000Z~",
            "2027-01-01T00:00:00Z~proposal-0001",
            "2027-01-01T00:00:00.000Z~proposal 0001",
            "２０２７-01-01T00:00:00.000~proposal-0001",
        ] {
            assert_eq!(mark(bad), None, "{bad:?}");
        }
    }
}
