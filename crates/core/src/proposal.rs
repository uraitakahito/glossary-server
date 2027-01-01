//! 提案の決まり。
//!
//! - 正本を替えるのは、承認された提案だけ。提案は「もとにしたバージョン」を持ち、承認の時に今のバージョンと違えば当てられない。
//! - 種類ごとに、書く欄が決まっている（[`Kind::check_fields`]）。
//! - 提案した者は、自分の提案を承認できない（[`same_person`]）。取り下げられるのは、出した主体だけ（[`same_subject`]）。

use std::fmt;

use crate::version::Version;

/// 提案の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// 用語を作る。
    TermCreate,
    /// 用語の表示名・説明・別名を直す。
    TermUpdate,
    /// 用語を消す。
    TermDelete,
    /// 消した用語を戻す。
    TermRestore,
    /// 用語集の表示名と説明を直す。
    GlossaryUpdate,
}

/// 提案に書いた欄（在るか無いか）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fields {
    pub term: bool,
    pub base_version: bool,
    pub base_revision: bool,
    pub display_name: bool,
    pub description: bool,
    pub synonyms: bool,
}

/// 欄の決まりに合わない訳。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldError {
    /// 要る欄が無い。
    Missing(&'static str),
    /// 書けない欄が在る。
    Unexpected(&'static str),
}

impl fmt::Display for FieldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FieldError::Missing(field) => write!(f, "{field} が要ります"),
            FieldError::Unexpected(field) => write!(f, "{field} は書けません"),
        }
    }
}

/// 欄の扱い。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rule {
    Required,
    Optional,
    Forbidden,
}

impl Kind {
    pub const ALL: [Kind; 5] = [
        Kind::TermCreate,
        Kind::TermUpdate,
        Kind::TermDelete,
        Kind::TermRestore,
        Kind::GlossaryUpdate,
    ];

    /// 保存と API の字。
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::TermCreate => "term_create",
            Kind::TermUpdate => "term_update",
            Kind::TermDelete => "term_delete",
            Kind::TermRestore => "term_restore",
            Kind::GlossaryUpdate => "glossary_update",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == s)
    }

    /// 用語集を直す提案か（ほかは用語の提案）。
    pub fn is_glossary(self) -> bool {
        self == Kind::GlossaryUpdate
    }

    /// 欄ごとの扱い（`term`・`baseVersion`・`baseRevision`・`displayName`・`description`・`synonyms` の順）。
    fn rules(self) -> [Rule; 6] {
        use Rule::{Forbidden as N, Optional as O, Required as R};
        match self {
            // 別名は、書かなければ空。
            Kind::TermCreate => [R, N, N, R, R, O],
            // 直す提案は 3 つとも書く（書いた物で全て置き換える。書き忘れで別名が消えないように）。
            Kind::TermUpdate => [R, R, N, R, R, R],
            Kind::TermDelete | Kind::TermRestore => [R, R, N, N, N, N],
            Kind::GlossaryUpdate => [N, N, R, R, R, N],
        }
    }

    /// 書いた欄が、種類の決まりに合うかを見る。
    pub fn check_fields(self, fields: Fields) -> Result<(), FieldError> {
        let present = [
            ("term", fields.term),
            ("baseVersion", fields.base_version),
            ("baseRevision", fields.base_revision),
            ("displayName", fields.display_name),
            ("description", fields.description),
            ("synonyms", fields.synonyms),
        ];
        for ((name, present), rule) in present.into_iter().zip(self.rules()) {
            match (rule, present) {
                (Rule::Required, false) => return Err(FieldError::Missing(name)),
                (Rule::Forbidden, true) => return Err(FieldError::Unexpected(name)),
                _ => {}
            }
        }
        Ok(())
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 用語の今（いちばん新しいバージョン）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermState {
    pub version: Version,
    /// 消したバージョンか。
    pub deleted: bool,
}

/// 提案を今の正本に当てられない訳。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stale {
    /// 作る用語が、もう在る。
    Exists,
    /// 作る用語は、消したバージョンを持つ（戻す提案で戻す）。
    Deleted,
    /// 直す・消す・戻す用語が無い。
    Missing,
    /// 直す・消す用語が、今は消えている。
    Gone,
    /// 戻す用語が、消えていない。
    NotDeleted,
    /// もとにしたバージョンが、今のバージョンでない（今のバージョンを持つ）。
    TermMoved(Version),
    /// もとにした用語集のバージョンが、今のバージョンでない（今のバージョンの番号を持つ）。
    GlossaryMoved(u32),
    /// バージョンがこれ以上上がらない。
    Exhausted,
}

impl fmt::Display for Stale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Stale::Exists => f.write_str("用語はもう在ります"),
            Stale::Deleted => {
                f.write_str("用語は消したバージョンを持ちます（term_restore の提案で戻します）")
            }
            Stale::Missing => f.write_str("用語が在りません"),
            Stale::Gone => f.write_str("用語は今は消えています"),
            Stale::NotDeleted => f.write_str("用語は消えていません"),
            Stale::TermMoved(current) => write!(
                f,
                "もとにしたバージョンが今のバージョン（{current}）と違います。今のバージョンをもとに出し直します"
            ),
            Stale::GlossaryMoved(current) => write!(
                f,
                "もとにした用語集のバージョンが今のバージョン（{current}）と違います。今のバージョンをもとに出し直します"
            ),
            Stale::Exhausted => f.write_str("バージョンをこれ以上上げられません"),
        }
    }
}

/// 用語の提案を、今の用語に当てる。承認でできるバージョンと、そのバージョンが消したバージョンかを返す。
///
/// 出す時にも、承認の時にも同じ決まりで見る（出した後に正本が替われば、承認の時に当てられない）。
/// `kind` が用語集の提案なら、用語には当てられない（呼ぶ側の誤り）。
pub fn next_term(
    kind: Kind,
    base: Option<Version>,
    current: Option<TermState>,
) -> Result<(Version, bool), Stale> {
    let based = |current: TermState| {
        if base == Some(current.version) {
            current.version.next().ok_or(Stale::Exhausted)
        } else {
            Err(Stale::TermMoved(current.version))
        }
    };
    match (kind, current) {
        (Kind::TermCreate, None) => Ok((Version::FIRST, false)),
        (Kind::TermCreate, Some(current)) if current.deleted => Err(Stale::Deleted),
        (Kind::TermCreate, Some(_)) => Err(Stale::Exists),
        (_, None) => Err(Stale::Missing),
        (Kind::TermUpdate | Kind::TermDelete, Some(current)) if current.deleted => Err(Stale::Gone),
        (Kind::TermUpdate, Some(current)) => Ok((based(current)?, false)),
        (Kind::TermDelete, Some(current)) => Ok((based(current)?, true)),
        (Kind::TermRestore, Some(current)) if !current.deleted => Err(Stale::NotDeleted),
        (Kind::TermRestore, Some(current)) => Ok((based(current)?, false)),
        (Kind::GlossaryUpdate, Some(_)) => Err(Stale::Missing),
    }
}

/// 用語集を直す提案を、今の用語集に当てる。承認でできるバージョンの番号を返す。
pub fn next_revision(base: u32, current: u32) -> Result<u32, Stale> {
    if base != current {
        return Err(Stale::GlossaryMoved(current));
    }
    current.checked_add(1).ok_or(Stale::Exhausted)
}

/// 提案・決めをした者（IdP の利用者）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Person<'a> {
    /// 主体（`user:idp/<sub>`）。
    pub subject: &'a str,
    /// IdP の利用者の名。
    pub username: &'a str,
    /// token の発行元。
    pub issuer: &'a str,
}

/// 同じ主体か（同じ発行元の同じ主体）。**許す**側の照らしに使う（自分の提案を取り下げる・自分の決めの送り直し）。
///
/// 名では照らさない。名で許すと、IdP を作り直した後に同じ名で作られた別の人にも許す向きになる。
pub fn same_subject(a: Person<'_>, b: Person<'_>) -> bool {
    a.issuer == b.issuer && a.subject == b.subject
}

/// 同じ者か。同じ主体（[`same_subject`]）か、同じ利用者の名（大文字と小文字は分けない）なら、同じ者と見る。
/// **断る**側の照らしに使う（自分の提案は承認できない）。
///
/// 名でも照らすのは、IdP を作り直すと主体（`sub`）と発行元が替わるため。主体だけで照らすと、作り直しの後に、
/// 自分の前の提案を承認できてしまう。
pub fn same_person(a: Person<'_>, b: Person<'_>) -> bool {
    same_subject(a, b) || a.username.to_lowercase() == b.username.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    fn live(s: &str) -> Option<TermState> {
        Some(TermState {
            version: v(s),
            deleted: false,
        })
    }

    fn deleted(s: &str) -> Option<TermState> {
        Some(TermState {
            version: v(s),
            deleted: true,
        })
    }

    const NONE: Fields = Fields {
        term: false,
        base_version: false,
        base_revision: false,
        display_name: false,
        description: false,
        synonyms: false,
    };

    #[test]
    fn 種類の字は_読みと書きで同じ() {
        for kind in Kind::ALL {
            assert_eq!(Kind::parse(kind.as_str()), Some(kind));
            assert_eq!(kind.to_string(), kind.as_str());
        }
        assert_eq!(Kind::parse("term_rename"), None);
        assert_eq!(Kind::parse("TERM_CREATE"), None);
        assert_eq!(Kind::parse(""), None);
    }

    #[test]
    fn 種類ごとに_要る欄と書けない欄が決まっている() {
        let create = Fields {
            term: true,
            display_name: true,
            description: true,
            ..NONE
        };
        assert_eq!(Kind::TermCreate.check_fields(create), Ok(()));
        // 別名は、作る時は書かなくてよい。
        assert_eq!(
            Kind::TermCreate.check_fields(Fields {
                synonyms: true,
                ..create
            }),
            Ok(())
        );
        assert_eq!(
            Kind::TermCreate.check_fields(Fields {
                base_version: true,
                ..create
            }),
            Err(FieldError::Unexpected("baseVersion"))
        );
        assert_eq!(
            Kind::TermCreate.check_fields(Fields {
                description: false,
                ..create
            }),
            Err(FieldError::Missing("description"))
        );

        let update = Fields {
            base_version: true,
            synonyms: true,
            ..create
        };
        assert_eq!(Kind::TermUpdate.check_fields(update), Ok(()));
        // 直す時は、別名も書く。
        assert_eq!(
            Kind::TermUpdate.check_fields(Fields {
                synonyms: false,
                ..update
            }),
            Err(FieldError::Missing("synonyms"))
        );
        assert_eq!(
            Kind::TermUpdate.check_fields(Fields {
                base_version: false,
                ..update
            }),
            Err(FieldError::Missing("baseVersion"))
        );

        let delete = Fields {
            term: true,
            base_version: true,
            ..NONE
        };
        for kind in [Kind::TermDelete, Kind::TermRestore] {
            assert_eq!(kind.check_fields(delete), Ok(()));
            assert_eq!(
                kind.check_fields(Fields {
                    display_name: true,
                    ..delete
                }),
                Err(FieldError::Unexpected("displayName"))
            );
            assert_eq!(
                kind.check_fields(Fields {
                    term: false,
                    ..delete
                }),
                Err(FieldError::Missing("term"))
            );
        }

        let glossary = Fields {
            base_revision: true,
            display_name: true,
            description: true,
            ..NONE
        };
        assert_eq!(Kind::GlossaryUpdate.check_fields(glossary), Ok(()));
        assert_eq!(
            Kind::GlossaryUpdate.check_fields(Fields {
                term: true,
                ..glossary
            }),
            Err(FieldError::Unexpected("term"))
        );
        assert_eq!(
            Kind::GlossaryUpdate.check_fields(Fields {
                base_revision: false,
                ..glossary
            }),
            Err(FieldError::Missing("baseRevision"))
        );
        assert_eq!(
            Kind::GlossaryUpdate.check_fields(Fields {
                synonyms: true,
                ..glossary
            }),
            Err(FieldError::Unexpected("synonyms"))
        );
    }

    #[test]
    fn 作る提案は_用語が無い時だけ当たり_バージョンは_0_1() {
        assert_eq!(
            next_term(Kind::TermCreate, None, None),
            Ok((Version::FIRST, false))
        );
        assert_eq!(
            next_term(Kind::TermCreate, None, live("0.3")),
            Err(Stale::Exists)
        );
        assert_eq!(
            next_term(Kind::TermCreate, None, deleted("0.4")),
            Err(Stale::Deleted)
        );
    }

    #[test]
    fn 直す_消す提案は_もとにしたバージョンが今のバージョンの時だけ当たり_バージョンは_0_1_上がる()
    {
        assert_eq!(
            next_term(Kind::TermUpdate, Some(v("0.3")), live("0.3")),
            Ok((v("0.4"), false))
        );
        assert_eq!(
            next_term(Kind::TermDelete, Some(v("1.9")), live("1.9")),
            Ok((v("2.0"), true))
        );
        for kind in [Kind::TermUpdate, Kind::TermDelete] {
            assert_eq!(
                next_term(kind, Some(v("0.3")), live("0.4")),
                Err(Stale::TermMoved(v("0.4")))
            );
            assert_eq!(
                next_term(kind, None, live("0.4")),
                Err(Stale::TermMoved(v("0.4")))
            );
            assert_eq!(next_term(kind, Some(v("0.3")), None), Err(Stale::Missing));
            assert_eq!(
                next_term(kind, Some(v("0.3")), deleted("0.3")),
                Err(Stale::Gone)
            );
        }
    }

    #[test]
    fn 戻す提案は_消した用語にだけ当たる() {
        assert_eq!(
            next_term(Kind::TermRestore, Some(v("0.4")), deleted("0.4")),
            Ok((v("0.5"), false))
        );
        assert_eq!(
            next_term(Kind::TermRestore, Some(v("0.4")), live("0.4")),
            Err(Stale::NotDeleted)
        );
        assert_eq!(
            next_term(Kind::TermRestore, Some(v("0.3")), deleted("0.4")),
            Err(Stale::TermMoved(v("0.4")))
        );
        assert_eq!(
            next_term(Kind::TermRestore, Some(v("0.4")), None),
            Err(Stale::Missing)
        );
    }

    #[test]
    fn バージョンが上限なら_当てられない() {
        let top = Version::from_tenths(u32::MAX).unwrap();
        assert_eq!(
            next_term(
                Kind::TermUpdate,
                Some(top),
                Some(TermState {
                    version: top,
                    deleted: false
                })
            ),
            Err(Stale::Exhausted)
        );
        assert_eq!(next_revision(u32::MAX, u32::MAX), Err(Stale::Exhausted));
    }

    #[test]
    fn 用語集の提案は_用語に当てられない() {
        assert_eq!(
            next_term(Kind::GlossaryUpdate, None, None),
            Err(Stale::Missing)
        );
        assert_eq!(
            next_term(Kind::GlossaryUpdate, None, live("0.1")),
            Err(Stale::Missing)
        );
    }

    #[test]
    fn 用語集を直す提案は_もとにしたバージョンが今のバージョンの時だけ当たる() {
        assert_eq!(next_revision(1, 1), Ok(2));
        assert_eq!(next_revision(1, 2), Err(Stale::GlossaryMoved(2)));
        assert_eq!(next_revision(3, 2), Err(Stale::GlossaryMoved(2)));
    }

    #[test]
    fn 同じ者かは_主体と発行元か_利用者の名で見る() {
        let a = Person {
            subject: "user:idp/00000000-0000-4000-8000-000000000001",
            username: "example-user",
            issuer: "http://idp.example/pool-1",
        };
        assert!(same_person(a, a));
        assert!(same_subject(a, a));
        // 許す側の照らしは、名が同じでも、主体か発行元が違えば別の者。
        assert!(!same_subject(
            a,
            Person {
                subject: "user:idp/00000000-0000-4000-8000-000000000009",
                ..a
            }
        ));
        assert!(!same_subject(
            a,
            Person {
                issuer: "http://idp.example/pool-2",
                ..a
            }
        ));
        // IdP を作り直した後（主体と発行元が替わった）でも、名が同じなら同じ者。
        assert!(same_person(
            a,
            Person {
                subject: "user:idp/00000000-0000-4000-8000-000000000009",
                username: "Example-User",
                issuer: "http://idp.example/pool-2",
            }
        ));
        // 名が違っても、同じ発行元の同じ主体なら同じ者。
        assert!(same_person(
            a,
            Person {
                username: "renamed-user",
                ..a
            }
        ));
        // 別の発行元の同じ主体は、名が違えば別の者。
        assert!(!same_person(
            a,
            Person {
                username: "another-user",
                issuer: "http://idp.example/pool-2",
                ..a
            }
        ));
        assert!(!same_person(
            a,
            Person {
                subject: "user:idp/00000000-0000-4000-8000-000000000002",
                username: "another-user",
                ..a
            }
        ));
    }

    #[test]
    fn 訳の字は_今のバージョンを出す() {
        assert!(Stale::TermMoved(v("0.4")).to_string().contains("0.4"));
        assert!(Stale::GlossaryMoved(7).to_string().contains('7'));
        assert!(FieldError::Missing("term").to_string().starts_with("term "));
    }
}
