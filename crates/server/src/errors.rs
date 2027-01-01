//! 操作に共通の誤りの作り方。
use axum::http::{HeaderName, StatusCode, header};
use axum::response::{IntoResponse, Response};
use glossary_server_sdk::error::{
    ApproveProposalError, Conflict, CreateGlossaryError, Forbidden, GetCallerError,
    GetGlossaryError, GetProposalError, GetTermError, GetTermRevisionError, InternalError,
    ListGlossariesError, ListGlossaryRevisionsError, ListProposalsError, ListTermRevisionsError,
    ListTermsError, NotFound, PutProposalError, RejectProposalError, SearchTermsError,
    Unauthorized, Unavailable, ValidationException, WithdrawProposalError,
};

/// 生成した層の外（守りの層・手の道）で返す誤りの答え。生成した層の誤りと同じ restJson1 の形にする:
/// header `X-Amzn-Errortype` に定義の型の名（`kind`）、本文は JSON の `{"message":…}`。
pub fn reply(status: StatusCode, kind: &'static str, message: &str) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (HeaderName::from_static("x-amzn-errortype"), kind),
        ],
        serde_json::json!({ "message": message }).to_string(),
    )
        .into_response()
}

/// 混んでいる時の字。
const BUSY: &str = "混んでいます。少し待って送り直してください";
/// server の中の失敗の字（訳は記録にだけ書く）。
const INTERNAL: &str = "server の中で失敗しました";

/// 操作の失敗。
#[derive(Debug)]
pub enum Failure {
    /// 混んでいる（503。送り直せば通る見込み）。
    Busy,
    /// server の中の失敗（500）。訳は作った時に記録に書いてある。
    Internal,
    /// 引数の誤り（400）。定義の形では言えない決まり（ページの印・バージョンの字など）。
    Invalid(String),
    /// 名指した物が無い（404）。
    NotFound(String),
    /// token が無い・受けられない（401）。
    Unauthorized(String),
    /// token の確かめか権限の判定ができない（503。許すとも許さないとも言っていない）。
    Undecided(String),
    /// 権限が無い・自分の提案を承認しようとした・他人の提案を取り下げようとした（403）。
    Forbidden(String),
    /// 今の状態と合わない（409）。
    Conflict(String),
}

impl Failure {
    /// DB の誤り。接続を待ちきれなければ混んでいる、ほかは中の失敗。
    pub fn db(operation: &str, error: sqlx::Error) -> Self {
        match error {
            sqlx::Error::PoolTimedOut => Failure::Busy,
            error => Failure::internal(operation, &error),
        }
    }

    /// 中の失敗。訳を記録に書く（字は答えに出さない）。
    pub fn internal(operation: &str, error: &dyn std::fmt::Display) -> Self {
        tracing::error!(operation, %error, "internal failure");
        Failure::Internal
    }

    /// 1 行の欄（表示名・別名・訳・名乗り・添え書き）に、書けない字が在れば 400。
    pub fn line(field: &str, text: &str) -> Result<(), Self> {
        Self::printable(field, glossary_core::text::bad_in_line(text))
    }

    /// いく行かの欄（説明）に、書けない字（行分けと tab のほか）が在れば 400。
    pub fn lines(field: &str, text: &str) -> Result<(), Self> {
        Self::printable(field, glossary_core::text::bad_in_lines(text))
    }

    fn printable(field: &str, bad: Option<char>) -> Result<(), Self> {
        match bad {
            None => Ok(()),
            Some(c) => Err(Self::invalid(format!(
                "{field} に、書けない字（U+{:04X}）が在ります（制御字・字の向きを替える字・見えない字は書けません。行分けと tab を書けるのは説明だけです）",
                u32::from(c)
            ))),
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Failure::Invalid(message.into())
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Failure::NotFound(message.into())
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Failure::Unauthorized(message.into())
    }

    pub fn undecided(message: impl Into<String>) -> Self {
        Failure::Undecided(message.into())
    }

    pub fn forbidden(message: impl Into<String>) -> Self {
        Failure::Forbidden(message.into())
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Failure::Conflict(message.into())
    }

    fn busy() -> Unavailable {
        Unavailable {
            message: BUSY.to_owned(),
        }
    }

    fn internal_error() -> InternalError {
        InternalError {
            message: INTERNAL.to_owned(),
        }
    }

    fn validation(message: String) -> ValidationException {
        ValidationException {
            message,
            field_list: None,
        }
    }

    /// 返す形を持たない操作で起きた誤り（作りの誤り）。記録に書き、中の失敗で返す。
    fn unexpected(self) -> InternalError {
        tracing::error!(failure = ?self, "failure the operation cannot answer with");
        Failure::internal_error()
    }

    /// 生成した層の外の道（手の道）の答え（[`reply`] の形）。
    pub fn reply(self) -> Response {
        match self {
            Failure::Busy => reply(StatusCode::SERVICE_UNAVAILABLE, "Unavailable", BUSY),
            Failure::Internal => {
                reply(StatusCode::INTERNAL_SERVER_ERROR, "InternalError", INTERNAL)
            }
            Failure::Invalid(m) => reply(StatusCode::BAD_REQUEST, "ValidationException", &m),
            Failure::NotFound(m) => reply(StatusCode::NOT_FOUND, "NotFound", &m),
            Failure::Unauthorized(m) => reply(StatusCode::UNAUTHORIZED, "Unauthorized", &m),
            Failure::Undecided(m) => reply(StatusCode::SERVICE_UNAVAILABLE, "Unavailable", &m),
            Failure::Forbidden(m) => reply(StatusCode::FORBIDDEN, "Forbidden", &m),
            Failure::Conflict(m) => reply(StatusCode::CONFLICT, "Conflict", &m),
        }
    }
}

/// 操作の誤りの型に、[`Failure`] からの移しを付ける。`:` の後ろに、その操作が返せる失敗を並べる
/// （混んでいる・中の失敗は、どの操作も返せる）。並べていない失敗が起きたら、作りの誤りなので、記録に書いて中の失敗で返す。
macro_rules! from_failure {
    ($error:ident: $($kind:ident),*) => {
        impl From<Failure> for $error {
            fn from(failure: Failure) -> Self {
                $(
                    let failure = match failure {
                        Failure::$kind(message) => return from_failure!(@answer $error $kind message),
                        other => other,
                    };
                )*
                match failure {
                    Failure::Busy => $error::Unavailable(Failure::busy()),
                    Failure::Internal => $error::InternalError(Failure::internal_error()),
                    other => $error::InternalError(other.unexpected()),
                }
            }
        }
    };
    (@answer $error:ident Invalid $m:ident) => {
        $error::ValidationException(Failure::validation($m))
    };
    (@answer $error:ident NotFound $m:ident) => {
        $error::NotFound(NotFound { message: $m })
    };
    (@answer $error:ident Unauthorized $m:ident) => {
        $error::Unauthorized(Unauthorized { message: $m })
    };
    (@answer $error:ident Undecided $m:ident) => {
        $error::Unavailable(Unavailable { message: $m })
    };
    (@answer $error:ident Forbidden $m:ident) => {
        $error::Forbidden(Forbidden { message: $m })
    };
    (@answer $error:ident Conflict $m:ident) => {
        $error::Conflict(Conflict { message: $m })
    };
}

// 読む操作。
from_failure!(ListGlossariesError: Invalid);
from_failure!(GetGlossaryError: Invalid, NotFound);
from_failure!(ListGlossaryRevisionsError: Invalid, NotFound);
from_failure!(ListTermsError: Invalid, NotFound);
from_failure!(GetTermError: Invalid, NotFound);
from_failure!(ListTermRevisionsError: Invalid, NotFound);
from_failure!(GetTermRevisionError: Invalid, NotFound);
from_failure!(SearchTermsError: Invalid);
from_failure!(ListProposalsError: Invalid);
from_failure!(GetProposalError: Invalid, NotFound);

// token の要る操作。
from_failure!(GetCallerError: Unauthorized, Undecided);
from_failure!(CreateGlossaryError: Invalid, Unauthorized, Undecided, Forbidden, Conflict);
from_failure!(PutProposalError: Invalid, Unauthorized, Undecided, Forbidden, NotFound, Conflict);
from_failure!(WithdrawProposalError: Invalid, Unauthorized, Undecided, Forbidden, NotFound, Conflict);
from_failure!(ApproveProposalError: Invalid, Unauthorized, Undecided, Forbidden, NotFound, Conflict);
from_failure!(RejectProposalError: Invalid, Unauthorized, Undecided, Forbidden, NotFound, Conflict);
