//! 操作に共通の誤りの作り方。
use axum::http::{HeaderName, StatusCode, header};
use axum::response::{IntoResponse, Response};
use glossary_server_sdk::error::{
    GetCallerError, GetGlossaryError, GetTermError, GetTermRevisionError, InternalError,
    ListGlossariesError, ListGlossaryRevisionsError, ListTermRevisionsError, ListTermsError,
    NotFound, SearchTermsError, Unauthorized, Unavailable, ValidationException,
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
    /// 引数の誤り（400）。定義の形では言えない決まり（ページの印・版の字など）。
    Invalid(String),
    /// 名指した物が無い（404）。
    NotFound(String),
    /// token が無い・受けられない（401）。
    Unauthorized(String),
    /// token の確かめか権限の判定ができない（503。許すとも許さないとも言っていない）。
    Undecided(String),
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
        }
    }
}

/// 引数の誤りも、名指した物が無いことも返す操作。
macro_rules! from_failure_all {
    ($($error:ident),*) => {$(
        impl From<Failure> for $error {
            fn from(failure: Failure) -> Self {
                match failure {
                    Failure::Busy => $error::Unavailable(Failure::busy()),
                    Failure::Internal => $error::InternalError(Failure::internal_error()),
                    Failure::Invalid(m) => $error::ValidationException(Failure::validation(m)),
                    Failure::NotFound(message) => $error::NotFound(NotFound { message }),
                    other @ (Failure::Unauthorized(_) | Failure::Undecided(_)) => {
                        $error::InternalError(other.unexpected())
                    }
                }
            }
        }
    )*};
}

/// 名指す物の無い操作（無いと言う誤りを持たない）。
macro_rules! from_failure_invalid {
    ($($error:ident),*) => {$(
        impl From<Failure> for $error {
            fn from(failure: Failure) -> Self {
                match failure {
                    Failure::Busy => $error::Unavailable(Failure::busy()),
                    Failure::Internal => $error::InternalError(Failure::internal_error()),
                    Failure::Invalid(m) => $error::ValidationException(Failure::validation(m)),
                    other @ (Failure::NotFound(_)
                    | Failure::Unauthorized(_)
                    | Failure::Undecided(_)) => $error::InternalError(other.unexpected()),
                }
            }
        }
    )*};
}

from_failure_all!(
    GetGlossaryError,
    ListGlossaryRevisionsError,
    ListTermsError,
    GetTermError,
    ListTermRevisionsError,
    GetTermRevisionError
);

from_failure_invalid!(ListGlossariesError, SearchTermsError);

/// token の主体を返す操作（引数も、名指す物も無い）。
impl From<Failure> for GetCallerError {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Busy => GetCallerError::Unavailable(Failure::busy()),
            Failure::Internal => GetCallerError::InternalError(Failure::internal_error()),
            Failure::Unauthorized(message) => {
                GetCallerError::Unauthorized(Unauthorized { message })
            }
            Failure::Undecided(message) => GetCallerError::Unavailable(Unavailable { message }),
            other @ (Failure::Invalid(_) | Failure::NotFound(_)) => {
                GetCallerError::InternalError(other.unexpected())
            }
        }
    }
}
