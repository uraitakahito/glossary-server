//! 一覧のページ送りと、DB の字を答えの形にする所（どの読む操作も使う）。
use aws_smithy_types::DateTime;
use aws_smithy_types::date_time::Format;
use glossary_core::version::Version;

use crate::errors::Failure;

/// `maxResults` を書かない時の 1 ページの数（上限 100 は定義が見る）。
pub const DEFAULT_PAGE: i32 = 50;

/// 1 ページの数。
pub fn size(max_results: Option<i32>) -> i64 {
    i64::from(max_results.unwrap_or(DEFAULT_PAGE))
}

/// `nextToken` を読む。読めなければ引数の誤り（400）。
/// 印は、前のページの最後の行の並びの鍵（名・FQN・バージョンの番号）の字で、同じ絞りの次のページにだけ使える。
pub fn token<T>(
    next_token: Option<&str>,
    parse: impl Fn(&str) -> Option<T>,
) -> Result<Option<T>, Failure> {
    next_token
        .map(|token| parse(token).ok_or_else(|| Failure::invalid("nextToken を読めません")))
        .transpose()
}

/// `page + 1` 行まで読んだ行を 1 ページに切り、次のページが在れば、最後の行から印を作る。
pub fn cut<R>(rows: &mut Vec<R>, page: i64, key: impl Fn(&R) -> String) -> Option<String> {
    let page = usize::try_from(page).unwrap_or(usize::MAX);
    if rows.len() > page {
        rows.truncate(page);
        rows.last().map(key)
    } else {
        None
    }
}

/// DB の時刻の字を、答えの時刻にする。
pub fn time(operation: &str, stamp: &str) -> Result<DateTime, Failure> {
    DateTime::from_str(stamp, Format::DateTime).map_err(|e| Failure::internal(operation, &e))
}

/// DB のバージョン（10 倍の整数）を、バージョンにする。
pub fn version(operation: &str, tenths: i64) -> Result<Version, Failure> {
    u32::try_from(tenths)
        .ok()
        .and_then(Version::from_tenths)
        .ok_or_else(|| Failure::internal(operation, &format!("バージョン {tenths} を読めない")))
}

/// DB のバージョンの番号を、答えの数にする。
pub fn number(operation: &str, revision: i64) -> Result<i32, Failure> {
    i32::try_from(revision).map_err(|e| Failure::internal(operation, &e))
}

/// DB の別名の字（JSON の配列）を、答えの並びにする。
pub fn synonyms(operation: &str, json: &str) -> Result<Vec<String>, Failure> {
    serde_json::from_str(json).map_err(|e| Failure::internal(operation, &e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cut_keeps_a_page_and_makes_a_token_only_when_more_rows_exist() {
        let mut rows = vec![1, 2, 3];
        assert_eq!(cut(&mut rows, 2, |n| n.to_string()), Some("2".to_owned()));
        assert_eq!(rows, [1, 2]);
        let mut rows = vec![1, 2];
        assert_eq!(cut(&mut rows, 2, |n| n.to_string()), None);
        assert_eq!(rows, [1, 2]);
    }

    #[test]
    fn token_is_none_when_absent_and_invalid_when_unreadable() {
        let parse = |s: &str| s.parse::<u32>().ok();
        assert_eq!(token(None, parse).ok(), Some(None));
        assert_eq!(token(Some("7"), parse).ok(), Some(Some(7)));
        assert!(matches!(token(Some("x"), parse), Err(Failure::Invalid(_))));
    }
}
