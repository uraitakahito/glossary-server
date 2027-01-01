//! 用語集と用語の名と、FQN（`<用語集>.<用語>`）の読み。
//!
//! - 名は英小文字・数字・`-` だけで、頭は英小文字か数字、長さは 63 字まで（`^[a-z0-9][a-z0-9-]{0,62}$`）。
//!   用語の名は docs の見出しの id になり、用語集の名は権限の区分の名になるので、どちらにも使える字だけを受ける。
//! - 名に `.` は入らないので、FQN は初めの `.` で 2 つに分かれる。親を持つ用語（子の用語）は無い。
//! - 大文字は受けない（寄せて読まない）。名は URL と見出しの id にそのまま出るので、書いた字と持つ字を同じにする。

use std::fmt;

/// 名の長さの上限（字 = byte。受ける字は ASCII だけ）。
pub const NAME_MAX_LEN: usize = 63;

/// 名として受ける形か（`^[a-z0-9][a-z0-9-]{0,62}$`）。
fn is_name(s: &str) -> bool {
    let bytes = s.as_bytes();
    let Some(&head) = bytes.first() else {
        return false;
    };
    bytes.len() <= NAME_MAX_LEN
        && (head.is_ascii_lowercase() || head.is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// 用語集の名（`example` など）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GlossaryName(String);

impl GlossaryName {
    /// 名を読む。受けない形なら `None`。
    pub fn parse(s: &str) -> Option<Self> {
        is_name(s).then(|| Self(s.to_owned()))
    }

    /// 名の字。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for GlossaryName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// 用語の名（`sample-term` など。用語集の中で 1 つ）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TermName(String);

impl TermName {
    /// 名を読む。受けない形なら `None`。
    pub fn parse(s: &str) -> Option<Self> {
        is_name(s).then(|| Self(s.to_owned()))
    }

    /// 名の字。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TermName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// 用語の FQN（`example.sample-term`）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fqn {
    glossary: GlossaryName,
    term: TermName,
}

impl Fqn {
    /// 用語集の名と用語の名から作る。
    pub fn new(glossary: GlossaryName, term: TermName) -> Self {
        Self { glossary, term }
    }

    /// `<用語集>.<用語>` を読む。`.` が無い・2 つ以上在る・どちらかの名が受けない形なら `None`。
    pub fn parse(s: &str) -> Option<Self> {
        let (glossary, term) = s.split_once('.')?;
        Some(Self {
            glossary: GlossaryName::parse(glossary)?,
            term: TermName::parse(term)?,
        })
    }

    /// 用語集の名。
    pub fn glossary(&self) -> &GlossaryName {
        &self.glossary
    }

    /// 用語の名。
    pub fn term(&self) -> &TermName {
        &self.term
    }
}

impl fmt::Display for Fqn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.glossary, self.term)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 名は英小文字と数字とハイフンだけを受ける() {
        for ok in ["a", "0", "example", "sample-term", "a1-b2", "9lives", "a-"] {
            assert!(GlossaryName::parse(ok).is_some(), "{ok}");
            assert!(TermName::parse(ok).is_some(), "{ok}");
        }
        for ng in [
            "", "-a", "A", "Example", "a_b", "a.b", "a b", "a/b", " a", "a\n", "用語", "ａ",
        ] {
            assert!(GlossaryName::parse(ng).is_none(), "{ng:?}");
            assert!(TermName::parse(ng).is_none(), "{ng:?}");
        }
    }

    #[test]
    fn 名は_63_字まで() {
        let max = "a".repeat(NAME_MAX_LEN);
        assert!(TermName::parse(&max).is_some());
        assert!(TermName::parse(&format!("{max}a")).is_none());
        assert!(GlossaryName::parse(&format!("{max}a")).is_none());
    }

    #[test]
    fn fqn_は初めの点で_2_つに分かれる() {
        let fqn = Fqn::parse("example.sample-term").unwrap();
        assert_eq!(fqn.glossary().as_str(), "example");
        assert_eq!(fqn.term().as_str(), "sample-term");
        assert_eq!(fqn.to_string(), "example.sample-term");
        assert_eq!(
            fqn,
            Fqn::new(
                GlossaryName::parse("example").unwrap(),
                TermName::parse("sample-term").unwrap()
            )
        );
    }

    #[test]
    fn fqn_は点の数と名の形を見る() {
        for ng in [
            "",
            "example",
            ".term",
            "example.",
            "example.parent.child",
            "Example.term",
            "example.Term",
            "example. term",
        ] {
            assert!(Fqn::parse(ng).is_none(), "{ng:?}");
        }
    }
}
