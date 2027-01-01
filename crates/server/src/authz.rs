//! 権限を authzdesk に訊く（定義から作った client `authzdesk_client` で）。
//!
//! - 判定は控えず、問われるたびに訊く。送り直しはしない。
//! - 1 度の問い（つなぐ・送る・答えを読み終えるまでの全部）は [`TIMEOUT`] まで。authzdesk の判定の締め切り（1.5 秒）より長く取る。
//! - 届かない・時間切れ・2xx でない答え・読めない答えは、全て「判定できない」（[`Undecided`]）。許す側には倒さない。
//! - TLS の無い HTTP/1.1。`Host: 127.0.0.1` を付け（authzdesk の入口の守りは、この名の要求だけを通す。container の中から
//!   名で訊く時も同じ）、`Origin` は付けない。
use std::time::Duration;

use authzdesk_client::Client;
use authzdesk_client::config::retry::RetryConfig;
use authzdesk_client::config::timeout::TimeoutConfig;
use authzdesk_client::config::{BehaviorVersion, Config, Token};
use authzdesk_client::error::SdkError;
use authzdesk_client::types::{CheckBatchItem, CheckResult, Relation};

/// 1 度の問いにかけてよい長さ。
pub const TIMEOUT: Duration = Duration::from_secs(2);

/// authzdesk が 1 度に受ける問いの数。
const BATCH: usize = 50;

/// 判定できなかった訳。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Undecided {
    /// 時間切れ。
    Timeout,
    /// 届かない。
    Unconnected,
    /// 2xx でない答え（状態の数）。
    Status(u16),
    /// 答えを読めない・問いと数が合わない。
    Unreadable,
    /// 問いの 1 つを authzdesk が判定できなかった（authzdesk の誤りの印）。
    Item(String),
}

impl std::fmt::Display for Undecided {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Undecided::Timeout => f.write_str("timeout"),
            Undecided::Unconnected => f.write_str("unconnected"),
            Undecided::Status(status) => write!(f, "status {status}"),
            Undecided::Unreadable => f.write_str("unreadable answer"),
            Undecided::Item(code) => write!(f, "item error {code}"),
        }
    }
}

/// 1 つの問い（主体は、まとめて 1 人）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// 関係の名（`can_edit` など）。
    pub relation: String,
    /// 用語集の名。
    pub glossary: String,
}

/// authzdesk の居場所と、訊く client。
#[derive(Clone, Debug)]
pub struct Authz {
    /// 訊く先の頭（記録に出す）。
    api: String,
    client: Client,
    /// `<使い手>/<組>`。区分は `<これ>/<用語集の名>`。
    tenant: String,
    timeout: Duration,
}

impl Authz {
    pub fn new(api: &str, key: &str, tenant: &str, timeout: Duration) -> Self {
        // 接続は使い回さない（authzdesk の起こし直しの後に、切れた接続で 1 度落ちるのを避ける）。
        let http = aws_smithy_http_client::Builder::new()
            .pool_max_idle_per_host(0)
            .build_http();
        let config = Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .endpoint_url(api)
            .http_client(http)
            .bearer_token(Token::new(key, None))
            .retry_config(RetryConfig::disabled())
            .timeout_config(TimeoutConfig::builder().operation_timeout(timeout).build())
            .build();
        Self {
            api: api.to_owned(),
            client: Client::from_conf(config),
            tenant: tenant.to_owned(),
            timeout,
        }
    }

    /// 主体 1 人について、問いを並べて訊く。答えは問いと同じ並び。
    pub async fn check_batch(
        &self,
        subject: &str,
        questions: &[Question],
    ) -> Result<Vec<bool>, Undecided> {
        // 問いが多くて何度かに分けても、全部で 1 度の問いの長さまで。
        let asked = tokio::time::timeout(self.timeout, self.ask(subject, questions)).await;
        let answer = asked.unwrap_or(Err(Undecided::Timeout));
        if let Err(reason) = &answer {
            tracing::warn!(api = self.api, %reason, "cannot ask authzdesk");
        }
        answer
    }

    async fn ask(&self, subject: &str, questions: &[Question]) -> Result<Vec<bool>, Undecided> {
        let mut allowed = Vec::with_capacity(questions.len());
        for chunk in questions.chunks(BATCH) {
            let mut request = self.client.check_batch();
            for question in chunk {
                let item = CheckBatchItem::builder()
                    .subject(subject)
                    .relation(Relation::from(question.relation.as_str()))
                    .area(format!("{}/{}", self.tenant, question.glossary))
                    .build()
                    .map_err(|_| Undecided::Unreadable)?;
                request = request.checks(item);
            }
            let output = request
                .customize()
                .mutate_request(|request| {
                    request.headers_mut().insert("host", "127.0.0.1");
                })
                .send()
                .await
                .map_err(|e| match e {
                    SdkError::TimeoutError(_) => Undecided::Timeout,
                    SdkError::DispatchFailure(e) if e.is_timeout() => Undecided::Timeout,
                    SdkError::DispatchFailure(_) => Undecided::Unconnected,
                    SdkError::ServiceError(e) if !e.raw().status().is_success() => {
                        Undecided::Status(e.raw().status().as_u16())
                    }
                    SdkError::ResponseError(e) if !e.raw().status().is_success() => {
                        Undecided::Status(e.raw().status().as_u16())
                    }
                    _ => Undecided::Unreadable,
                })?;
            if output.results.len() != chunk.len() {
                return Err(Undecided::Unreadable);
            }
            for result in output.results {
                match result {
                    CheckResult::Allowed(yes) => allowed.push(yes),
                    CheckResult::Error(error) => return Err(Undecided::Item(error.code)),
                    _ => return Err(Undecided::Unreadable),
                }
            }
        }
        Ok(allowed)
    }
}
