//! 書く口の門: 要求の token を確かめ（[`crate::identity`]）、権限を authzdesk に訊く（[`crate::authz`]）。
//!
//! 読む操作は門を通らない（token も、IdP も、authzdesk も要らない）。token の要る操作だけが、handler の中で門を呼ぶ。
//! 確かめられない・判定できない時は、必ず断る（503。「許さない」とは分ける）。設定が無い server でも同じ。
use std::time::Duration;

use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;

use crate::authz::{Authz, Question};
use crate::config::AccessSettings;
use crate::errors::Failure;
use crate::identity::{Caller, Denied, Verifier};

pub use crate::authz::TIMEOUT;

/// 提案を出す時に訊く関係。
const EDIT_RELATION: &str = "can_edit";
/// 用語集を作る時に訊く関係（組の管理者）。
const MANAGE_RELATION: &str = "can_manage";

/// 要求の `Authorization: Bearer <token>` の token（無い・形が違えば `None`）。[`bearer`] がどの要求にも付ける。
#[derive(Clone)]
pub struct Bearer(pub Option<String>);

/// 要求から token を取り出して付ける層。401 の答えには `WWW-Authenticate: Bearer` を足す。
pub async fn bearer(mut request: Request, next: Next) -> Response {
    // scheme は大文字と小文字を問わない（RFC 9110）。
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim())
        .filter(|token| !token.is_empty() && !token.contains(char::is_whitespace))
        .map(str::to_owned);
    request.extensions_mut().insert(Bearer(token));
    let mut response = next.run(request).await;
    if response.status() == StatusCode::UNAUTHORIZED {
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    }
    response
}

/// 主体が、用語集 1 つにできる事。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ability {
    pub can_propose: bool,
    pub can_approve: bool,
}

struct Access {
    verifier: Verifier,
    authz: Authz,
    approve_relation: String,
}

/// 書く口の門。設定が無ければ閉じたまま（token の要る操作を全て 503 で断る）。
pub struct Gate(Option<Access>);

impl Gate {
    /// 設定の無い門。
    pub fn closed() -> Self {
        Gate(None)
    }

    /// `key` は authzdesk の使い手の鍵、`timeout` は IdP・authzdesk への 1 度の問いの上限（ふつうは [`TIMEOUT`]）。
    pub fn open(settings: &AccessSettings, key: &str, timeout: Duration) -> Result<Self, String> {
        Ok(Gate(Some(Access {
            verifier: Verifier::new(
                &settings.issuer,
                &settings.backchannel,
                &settings.client_ids,
                timeout,
            )?,
            authz: Authz::new(&settings.authzdesk_url, key, &settings.tenant, timeout),
            approve_relation: settings.approve_relation.clone(),
        })))
    }

    fn access(&self) -> Result<&Access, Failure> {
        self.0.as_ref().ok_or_else(|| {
            Failure::undecided("この server には、書く口の設定（IdP と authzdesk）がありません")
        })
    }

    /// 要求の token を確かめ、主体を返す。
    pub async fn caller(&self, bearer: &Bearer) -> Result<Caller, Failure> {
        let access = self.access()?;
        let Some(token) = bearer.0.as_deref() else {
            return Err(Failure::unauthorized(
                "Authorization: Bearer <access token> が要ります",
            ));
        };
        access.verifier.verify(token).await.map_err(|e| match e {
            Denied::Rejected(why) => Failure::unauthorized(why),
            Denied::Unavailable(why) => {
                tracing::warn!(reason = why, "cannot verify the token");
                Failure::undecided("token を確かめられません（IdP に届きません）")
            }
        })
    }

    /// 主体が、用語集ごとにできる事（`glossaries` と同じ並び）。
    pub async fn abilities(
        &self,
        caller: &Caller,
        glossaries: &[String],
    ) -> Result<Vec<Ability>, Failure> {
        let access = self.access()?;
        let questions: Vec<Question> = glossaries
            .iter()
            .flat_map(|glossary| {
                [EDIT_RELATION, access.approve_relation.as_str()].map(|relation| Question {
                    relation: relation.to_owned(),
                    glossary: glossary.clone(),
                })
            })
            .collect();
        let allowed = ask(access, caller, &questions).await?;
        // 用語集 1 つにつき、問いは 2 つ（提案・承認の順）。
        Ok(allowed
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[can_propose, can_approve]| Ability {
                can_propose,
                can_approve,
            })
            .collect())
    }

    /// 主体が、用語集 1 つにできる事。書く操作が、その操作のたびに訊く。
    pub async fn ability(&self, caller: &Caller, glossary: &str) -> Result<Ability, Failure> {
        let abilities = self.abilities(caller, &[glossary.to_owned()]).await?;
        // 問いと同じ数の答えが返る（合わなければ、判定できないとして断ってある）。
        abilities
            .first()
            .copied()
            .ok_or_else(|| Failure::undecided(UNDECIDED))
    }

    /// 主体が、その名の用語集を作ってよいか（区分の登録が無い名は、誰にも作れない）。
    pub async fn can_create(&self, caller: &Caller, glossary: &str) -> Result<bool, Failure> {
        let question = Question {
            relation: MANAGE_RELATION.to_owned(),
            glossary: glossary.to_owned(),
        };
        let allowed = ask(self.access()?, caller, &[question]).await?;
        allowed
            .first()
            .copied()
            .ok_or_else(|| Failure::undecided(UNDECIDED))
    }
}

/// 判定できない時の字。
const UNDECIDED: &str = "権限を判定できません（authzdesk が答えません）";

/// authzdesk に訊く。判定できなければ断る（許す側に倒さない）。
async fn ask(
    access: &Access,
    caller: &Caller,
    questions: &[Question],
) -> Result<Vec<bool>, Failure> {
    access
        .authz
        .check_batch(&caller.subject(), questions)
        .await
        .map_err(|_| Failure::undecided(UNDECIDED))
}
