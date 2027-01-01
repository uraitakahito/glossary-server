//! 用語を読む操作。今の用語は、いちばん新しい版（`term_revisions`）で、その版が消した印を持てば、今は無い。
//! 読む口に出るのは承認された版だけなので、状態はいつも `Approved`。
use std::sync::Arc;

use glossary_core::name::{Fqn, TermName};
use glossary_core::version::Version;
use glossary_server_sdk::error::{
    GetTermError, GetTermRevisionError, ListTermRevisionsError, ListTermsError, SearchTermsError,
};
use glossary_server_sdk::input::{
    GetTermInput, GetTermRevisionInput, ListTermRevisionsInput, ListTermsInput, SearchTermsInput,
};
use glossary_server_sdk::model::{Term, TermRevision};
use glossary_server_sdk::output::{
    GetTermOutput, GetTermRevisionOutput, ListTermRevisionsOutput, ListTermsOutput,
    SearchTermsOutput,
};

use crate::db::Db;
use crate::errors::Failure;
use crate::glossaries::require;
use crate::page;

/// 読む口に出る用語の状態。
const APPROVED: &str = "Approved";

/// 用語の版の列。
macro_rules! columns {
    () => {
        "t.glossary, t.name, t.version, t.display_name, t.description, t.synonyms, \
     t.deleted, t.source, t.created_at"
    };
}

/// 今の用語（いちばん新しい版で、消していない物）の絞り。
macro_rules! current {
    () => {
        "t.version = (select max(x.version) from term_revisions x \
                        where x.glossary = t.glossary and x.name = t.name) \
     and t.deleted = 0"
    };
}

#[derive(sqlx::FromRow)]
struct Row {
    glossary: String,
    name: String,
    version: i64,
    display_name: String,
    description: String,
    synonyms: String,
    deleted: bool,
    source: String,
    created_at: String,
}

impl Row {
    fn fqn(&self) -> String {
        format!("{}.{}", self.glossary, self.name)
    }

    /// 版の字（小数 1 桁）。
    fn version(&self, operation: &str) -> Result<String, Failure> {
        u32::try_from(self.version)
            .ok()
            .and_then(Version::from_tenths)
            .map(|version| version.to_string())
            .ok_or_else(|| Failure::internal(operation, &format!("版 {} を読めない", self.version)))
    }

    fn term(self, operation: &str) -> Result<Term, Failure> {
        Ok(Term {
            fully_qualified_name: self.fqn(),
            version: self.version(operation)?,
            synonyms: page::synonyms(operation, &self.synonyms)?,
            updated_at: page::time(operation, &self.created_at)?,
            glossary: self.glossary,
            name: self.name,
            display_name: self.display_name,
            description: self.description,
            status: APPROVED.to_owned(),
        })
    }

    fn revision(self, operation: &str) -> Result<TermRevision, Failure> {
        Ok(TermRevision {
            fully_qualified_name: self.fqn(),
            version: self.version(operation)?,
            synonyms: page::synonyms(operation, &self.synonyms)?,
            created_at: page::time(operation, &self.created_at)?,
            glossary: self.glossary,
            name: self.name,
            display_name: self.display_name,
            description: self.description,
            status: APPROVED.to_owned(),
            deleted: self.deleted,
            source: self.source,
        })
    }
}

fn terms(operation: &str, rows: Vec<Row>) -> Result<Vec<Term>, Failure> {
    rows.into_iter().map(|row| row.term(operation)).collect()
}

fn no_term(glossary: &str, term: &str) -> Failure {
    Failure::not_found(format!("用語 {glossary}.{term} は在りません"))
}

pub async fn list_terms(
    db: Arc<Db>,
    input: ListTermsInput,
) -> Result<ListTermsOutput, ListTermsError> {
    const OP: &str = "ListTerms";
    let after = page::token(input.next_token.as_deref(), TermName::parse)?;
    let size = page::size(input.max_results);
    let mut conn = db.read().acquire().await.map_err(|e| Failure::db(OP, e))?;
    require(&mut conn, OP, &input.glossary).await?;
    let mut rows = sqlx::query_as::<_, Row>(concat!(
        "select ",
        columns!(),
        " from term_revisions t \
         where t.glossary = ?1 and ",
        current!(),
        " and (?2 is null or t.name > ?2) \
         order by t.name limit ?3"
    ))
    .bind(&input.glossary)
    .bind(after.as_ref().map(TermName::as_str))
    .bind(size + 1)
    .fetch_all(&mut *conn)
    .await
    .map_err(|e| Failure::db(OP, e))?;
    let next_token = page::cut(&mut rows, size, |row| row.name.clone());
    Ok(ListTermsOutput {
        terms: terms(OP, rows)?,
        next_token,
    })
}

pub async fn get_term(db: Arc<Db>, input: GetTermInput) -> Result<GetTermOutput, GetTermError> {
    const OP: &str = "GetTerm";
    let row = sqlx::query_as::<_, Row>(concat!(
        "select ",
        columns!(),
        " from term_revisions t \
         where t.glossary = ?1 and t.name = ?2 and ",
        current!()
    ))
    .bind(&input.glossary)
    .bind(&input.term)
    .fetch_optional(db.read())
    .await
    .map_err(|e| Failure::db(OP, e))?
    .ok_or_else(|| no_term(&input.glossary, &input.term))?;
    Ok(GetTermOutput {
        term: row.term(OP)?,
    })
}

pub async fn list_term_revisions(
    db: Arc<Db>,
    input: ListTermRevisionsInput,
) -> Result<ListTermRevisionsOutput, ListTermRevisionsError> {
    const OP: &str = "ListTermRevisions";
    // 印は、前のページの最後の版の字（新しい順なので、次はそれより古い版）。
    let before = page::token(input.next_token.as_deref(), Version::parse)?;
    let size = page::size(input.max_results);
    let mut rows = sqlx::query_as::<_, Row>(concat!(
        "select ",
        columns!(),
        " from term_revisions t \
         where t.glossary = ?1 and t.name = ?2 and (?3 is null or t.version < ?3) \
         order by t.version desc limit ?4"
    ))
    .bind(&input.glossary)
    .bind(&input.term)
    .bind(before.map(Version::tenths))
    .bind(size + 1)
    .fetch_all(db.read())
    .await
    .map_err(|e| Failure::db(OP, e))?;
    // 版を 1 つも持たない用語は無い（消した用語は、消した版を持つ）。印の後ろが空なだけの時は、空のページを返す。
    if rows.is_empty() && before.is_none() {
        return Err(no_term(&input.glossary, &input.term).into());
    }
    let next_token = match (
        page::cut(&mut rows, size, |row| row.version.to_string()),
        rows.last(),
    ) {
        (Some(_), Some(row)) => Some(row.version(OP)?),
        _ => None,
    };
    let revisions = rows
        .into_iter()
        .map(|row| row.revision(OP))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ListTermRevisionsOutput {
        revisions,
        next_token,
    })
}

pub async fn get_term_revision(
    db: Arc<Db>,
    input: GetTermRevisionInput,
) -> Result<GetTermRevisionOutput, GetTermRevisionError> {
    const OP: &str = "GetTermRevision";
    let version = Version::parse(&input.version)
        .ok_or_else(|| Failure::invalid(format!("版 {} を読めません", input.version)))?;
    let row = sqlx::query_as::<_, Row>(concat!(
        "select ",
        columns!(),
        " from term_revisions t \
         where t.glossary = ?1 and t.name = ?2 and t.version = ?3"
    ))
    .bind(&input.glossary)
    .bind(&input.term)
    .bind(version.tenths())
    .fetch_optional(db.read())
    .await
    .map_err(|e| Failure::db(OP, e))?
    .ok_or_else(|| {
        Failure::not_found(format!(
            "用語 {}.{} の版 {version} は在りません",
            input.glossary, input.term
        ))
    })?;
    Ok(GetTermRevisionOutput {
        revision: row.revision(OP)?,
    })
}

pub async fn search_terms(
    db: Arc<Db>,
    input: SearchTermsInput,
) -> Result<SearchTermsOutput, SearchTermsError> {
    const OP: &str = "SearchTerms";
    let after = page::token(input.next_token.as_deref(), Fqn::parse)?;
    let size = page::size(input.max_results);
    // 英字は大文字・小文字を問わない（SQLite の lower と同じく、ASCII だけを小文字にして比べる）。
    let needle = input.q.to_ascii_lowercase();
    let mut rows = sqlx::query_as::<_, Row>(concat!("select ", columns!(), " from term_revisions t \
         where (?1 is null or t.glossary = ?1) and ", current!(), " \
           and (instr(lower(t.name), ?2) > 0 \
             or instr(lower(t.display_name), ?2) > 0 \
             or instr(lower(t.description), ?2) > 0 \
             or exists (select 1 from json_each(t.synonyms) s where instr(lower(s.value), ?2) > 0)) \
           and (?3 is null or (t.glossary, t.name) > (?3, ?4)) \
         order by t.glossary, t.name limit ?5"))
    .bind(input.glossary.as_deref())
    .bind(&needle)
    .bind(after.as_ref().map(|fqn| fqn.glossary().as_str()))
    .bind(after.as_ref().map(|fqn| fqn.term().as_str()))
    .bind(size + 1)
    .fetch_all(db.read())
    .await
    .map_err(|e| Failure::db(OP, e))?;
    let next_token = page::cut(&mut rows, size, Row::fqn);
    Ok(SearchTermsOutput {
        terms: terms(OP, rows)?,
        next_token,
    })
}
