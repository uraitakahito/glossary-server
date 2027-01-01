//! 「自分」の操作: token の主体と、用語集ごとにできる事。
use std::sync::Arc;

use glossary_server_sdk::error::GetCallerError;
use glossary_server_sdk::input::GetCallerInput;
use glossary_server_sdk::model::CallerGlossary;
use glossary_server_sdk::output::GetCallerOutput;
use glossary_server_sdk::server::Extension;

use crate::db::Db;
use crate::errors::Failure;
use crate::gate::{Bearer, Gate};

/// `GET /api/caller`。
pub async fn get_caller(
    db: Arc<Db>,
    gate: Arc<Gate>,
    _input: GetCallerInput,
    Extension(bearer): Extension<Bearer>,
) -> Result<GetCallerOutput, GetCallerError> {
    let caller = gate.caller(&bearer).await?;
    let names: Vec<String> = sqlx::query_scalar("select name from glossaries order by name")
        .fetch_all(db.read())
        .await
        .map_err(|e| Failure::db("GetCaller", e))?;
    let abilities = gate.abilities(&caller, &names).await?;
    Ok(GetCallerOutput {
        subject: caller.subject(),
        username: caller.username,
        issuer: caller.issuer,
        glossaries: names
            .into_iter()
            .zip(abilities)
            .map(|(glossary, ability)| CallerGlossary {
                glossary,
                can_propose: ability.can_propose,
                can_approve: ability.can_approve,
            })
            .collect(),
    })
}
