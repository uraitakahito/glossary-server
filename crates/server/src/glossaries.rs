//! 用語集を読む操作と、作る操作。今の用語集は、いちばん新しいバージョン（`glossary_revisions`）の表示名と説明を持つ。
//! 表示名と説明を直すのは提案（[`crate::proposals`]）で、ここには無い。
use std::sync::Arc;

use glossary_core::name::GlossaryName;
use glossary_server_sdk::error::{
    CreateGlossaryError, GetGlossaryError, ListGlossariesError, ListGlossaryRevisionsError,
};
use glossary_server_sdk::input::{
    CreateGlossaryInput, GetGlossaryInput, ListGlossariesInput, ListGlossaryRevisionsInput,
};
use glossary_server_sdk::model::{Glossary, GlossaryRevision};
use glossary_server_sdk::output::{
    CreateGlossaryOutput, GetGlossaryOutput, ListGlossariesOutput, ListGlossaryRevisionsOutput,
};
use glossary_server_sdk::server::Extension;
use sqlx::SqliteConnection;

use crate::db::{Db, now};
use crate::errors::Failure;
use crate::gate::{Bearer, Gate};
use crate::page;

/// 今の用語集の列（用語集と、そのいちばん新しいバージョン）。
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
        revision: page::number(operation, row.revision)?,
        updated_at: page::time(operation, &row.created_at)?,
    })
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
    // 印は、前のページの最後のバージョンの番号（新しい順なので、次はそれより小さいバージョン）。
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
                revision: page::number(OP, row.revision)?,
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

/// 用語集を作る（ただ 1 つ、提案を通らない書く操作）。
pub async fn create_glossary(
    db: Arc<Db>,
    gate: Arc<Gate>,
    input: CreateGlossaryInput,
    Extension(bearer): Extension<Bearer>,
) -> Result<CreateGlossaryOutput, CreateGlossaryError> {
    const OP: &str = "CreateGlossary";
    let caller = gate.caller(&bearer).await?;
    let name = &input.glossary;
    if GlossaryName::parse(name).is_none() {
        return Err(
            Failure::invalid(format!("glossary {name} が用語集の名の形でありません")).into(),
        );
    }
    Failure::line("displayName", &input.display_name)?;
    Failure::lines("description", &input.description)?;
    if !gate.can_create(&caller, name).await? {
        return Err(Failure::forbidden(format!(
            "用語集 {name} を作る権限がありません（組の管理者で、authzdesk にこの用語集の区分の登録が要ります）"
        ))
        .into());
    }
    let subject = caller.subject();
    let mut tx = db
        .write()
        .begin_with("begin immediate")
        .await
        .map_err(|e| Failure::db(OP, e))?;
    let first: Option<(String, String, String)> = sqlx::query_as(
        "select g.created_by, r.display_name, r.description \
         from glossaries g join glossary_revisions r on r.glossary = g.name and r.revision = 1 \
         where g.name = ?1",
    )
    .bind(name)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|e| Failure::db(OP, e))?;
    match first {
        // 同じ主体の同じ要求の送り直しは、初めの用語集を返す。
        Some((by, display_name, description))
            if by == subject
                && display_name == input.display_name
                && description == input.description => {}
        Some(_) => {
            return Err(Failure::conflict(format!("用語集 {name} は、もう在ります")).into());
        }
        None => {
            let at = now();
            sqlx::query(
                "insert into glossaries (name, created_by, created_at) values (?1, ?2, ?3)",
            )
            .bind(name)
            .bind(&subject)
            .bind(&at)
            .execute(&mut *tx)
            .await
            .map_err(|e| Failure::db(OP, e))?;
            sqlx::query(
                "insert into glossary_revisions \
                 (glossary, revision, display_name, description, source, decided_by, created_at) \
                 values (?1, 1, ?2, ?3, 'create', ?4, ?5)",
            )
            .bind(name)
            .bind(&input.display_name)
            .bind(&input.description)
            .bind(&subject)
            .bind(&at)
            .execute(&mut *tx)
            .await
            .map_err(|e| Failure::db(OP, e))?;
            tracing::info!(
                operation = OP,
                glossary = name,
                subject,
                username = caller.username,
                "glossary created"
            );
        }
    }
    let row = sqlx::query_as::<_, Row>(concat!(current!(), " where g.name = ?1"))
        .bind(name)
        .fetch_one(&mut *tx)
        .await
        .map_err(|e| Failure::db(OP, e))?;
    tx.commit().await.map_err(|e| Failure::db(OP, e))?;
    Ok(CreateGlossaryOutput {
        glossary: glossary(OP, row)?,
    })
}
