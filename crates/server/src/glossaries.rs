//! 用語集を読む操作。今の用語集は、いちばん新しい版（`glossary_revisions`）の表示名と説明を持つ。
use std::sync::Arc;

use glossary_core::name::GlossaryName;
use glossary_server_sdk::error::{
    GetGlossaryError, ListGlossariesError, ListGlossaryRevisionsError,
};
use glossary_server_sdk::input::{
    GetGlossaryInput, ListGlossariesInput, ListGlossaryRevisionsInput,
};
use glossary_server_sdk::model::{Glossary, GlossaryRevision};
use glossary_server_sdk::output::{
    GetGlossaryOutput, ListGlossariesOutput, ListGlossaryRevisionsOutput,
};
use sqlx::SqliteConnection;

use crate::db::Db;
use crate::errors::Failure;
use crate::page;

/// 今の用語集の列（用語集と、そのいちばん新しい版）。
macro_rules! current {
    () => {
        "select g.name, r.revision, r.display_name, r.description, r.created_at \
     from glossaries g \
     join glossary_revisions r on r.glossary = g.name \
      and r.revision = (select max(x.revision) from glossary_revisions x where x.glossary = g.name)"
    };
}

#[derive(sqlx::FromRow)]
struct Row {
    name: String,
    revision: i64,
    display_name: String,
    description: String,
    created_at: String,
}

fn glossary(operation: &str, row: Row) -> Result<Glossary, Failure> {
    Ok(Glossary {
        name: row.name,
        display_name: row.display_name,
        description: row.description,
        revision: number(operation, row.revision)?,
        updated_at: page::time(operation, &row.created_at)?,
    })
}

/// DB の版の番号を、答えの数にする。
fn number(operation: &str, revision: i64) -> Result<i32, Failure> {
    i32::try_from(revision).map_err(|e| Failure::internal(operation, &e))
}

/// 用語集が在るかを見る。無ければ 404。用語の操作も使う。
pub(crate) async fn require(
    conn: &mut SqliteConnection,
    operation: &str,
    glossary: &str,
) -> Result<(), Failure> {
    let found: Option<i64> = sqlx::query_scalar("select 1 from glossaries where name = ?1")
        .bind(glossary)
        .fetch_optional(conn)
        .await
        .map_err(|e| Failure::db(operation, e))?;
    match found {
        Some(_) => Ok(()),
        None => Err(Failure::not_found(format!(
            "用語集 {glossary} は在りません"
        ))),
    }
}

pub async fn list_glossaries(
    db: Arc<Db>,
    input: ListGlossariesInput,
) -> Result<ListGlossariesOutput, ListGlossariesError> {
    const OP: &str = "ListGlossaries";
    let after = page::token(input.next_token.as_deref(), GlossaryName::parse)?;
    let size = page::size(input.max_results);
    let mut rows = sqlx::query_as::<_, Row>(concat!(
        current!(),
        " where (?1 is null or g.name > ?1) order by g.name limit ?2"
    ))
    .bind(after.as_ref().map(GlossaryName::as_str))
    .bind(size + 1)
    .fetch_all(db.read())
    .await
    .map_err(|e| Failure::db(OP, e))?;
    let next_token = page::cut(&mut rows, size, |row| row.name.clone());
    let glossaries = rows
        .into_iter()
        .map(|row| glossary(OP, row))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ListGlossariesOutput {
        glossaries,
        next_token,
    })
}

pub async fn get_glossary(
    db: Arc<Db>,
    input: GetGlossaryInput,
) -> Result<GetGlossaryOutput, GetGlossaryError> {
    const OP: &str = "GetGlossary";
    let row = sqlx::query_as::<_, Row>(concat!(current!(), " where g.name = ?1"))
        .bind(&input.glossary)
        .fetch_optional(db.read())
        .await
        .map_err(|e| Failure::db(OP, e))?
        .ok_or_else(|| Failure::not_found(format!("用語集 {} は在りません", input.glossary)))?;
    Ok(GetGlossaryOutput {
        glossary: glossary(OP, row)?,
    })
}

#[derive(sqlx::FromRow)]
struct RevisionRow {
    glossary: String,
    revision: i64,
    display_name: String,
    description: String,
    source: String,
    created_at: String,
}

pub async fn list_glossary_revisions(
    db: Arc<Db>,
    input: ListGlossaryRevisionsInput,
) -> Result<ListGlossaryRevisionsOutput, ListGlossaryRevisionsError> {
    const OP: &str = "ListGlossaryRevisions";
    // 印は、前のページの最後の版の番号（新しい順なので、次はそれより小さい版）。
    let before = page::token(input.next_token.as_deref(), |token| {
        token.parse::<i64>().ok().filter(|n| *n >= 1)
    })?;
    let size = page::size(input.max_results);
    let mut conn = db.read().acquire().await.map_err(|e| Failure::db(OP, e))?;
    require(&mut conn, OP, &input.glossary).await?;
    let mut rows = sqlx::query_as::<_, RevisionRow>(
        "select glossary, revision, display_name, description, source, created_at \
         from glossary_revisions \
         where glossary = ?1 and (?2 is null or revision < ?2) \
         order by revision desc limit ?3",
    )
    .bind(&input.glossary)
    .bind(before)
    .bind(size + 1)
    .fetch_all(&mut *conn)
    .await
    .map_err(|e| Failure::db(OP, e))?;
    let next_token = page::cut(&mut rows, size, |row| row.revision.to_string());
    let revisions = rows
        .into_iter()
        .map(|row| {
            Ok(GlossaryRevision {
                glossary: row.glossary,
                revision: number(OP, row.revision)?,
                display_name: row.display_name,
                description: row.description,
                source: row.source,
                created_at: page::time(OP, &row.created_at)?,
            })
        })
        .collect::<Result<Vec<_>, Failure>>()?;
    Ok(ListGlossaryRevisionsOutput {
        revisions,
        next_token,
    })
}
