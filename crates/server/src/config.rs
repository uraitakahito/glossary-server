//! 書く口（token の確かめと権限の判定）の設定。環境から読む。
//!
//! | 名 | 中身 | 既定 |
//! |---|---|---|
//! | `GLOSSARY_SERVER_OIDC_ISSUER` | IdP の issuer（token の `iss` と字で照らす） | 無い（書く口を閉じる） |
//! | `GLOSSARY_SERVER_OIDC_BACKCHANNEL` | server が IdP に行く頭（discovery・JWKS）。`http://` だけ | issuer と同じ |
//! | `GLOSSARY_SERVER_OIDC_CLIENT_IDS` | 受ける app client の id（`,` で並べる） | 無い |
//! | `GLOSSARY_SERVER_AUTHZDESK_URL` | authzdesk の頭（`http://` だけ） | 無い |
//! | `GLOSSARY_SERVER_AUTHZDESK_KEY_FILE` | authzdesk の使い手の鍵を 1 行で書いた file の path | 無い |
//! | `GLOSSARY_SERVER_AUTHZDESK_TENANT` | authzdesk の `<使い手>/<組>`（区分は `<これ>/<用語集の名>`） | `glossary/default` |
//! | `GLOSSARY_SERVER_APPROVE_RELATION` | 承認・却下の時に訊く関係（固めた authzdesk の定義に在る名） | `can_manage` |
//!
//! 既定の無い 4 つは、全て書くか、全て書かない。全て書かなければ、server は読む口だけで起き、token の要る操作は 503 で断る。
//! 鍵そのものは環境に置かない（file で渡す）。
use authzdesk_client::types::Relation;

/// authzdesk の `<使い手>/<組>` の既定。
pub const DEFAULT_TENANT: &str = "glossary/default";
/// 承認・却下の時に訊く関係の既定（組の管理者）。
pub const DEFAULT_APPROVE_RELATION: &str = "can_manage";

/// 既定の無い 4 つ。
const REQUIRED: [&str; 4] = [
    "GLOSSARY_SERVER_OIDC_ISSUER",
    "GLOSSARY_SERVER_OIDC_CLIENT_IDS",
    "GLOSSARY_SERVER_AUTHZDESK_URL",
    "GLOSSARY_SERVER_AUTHZDESK_KEY_FILE",
];

/// 書く口の設定。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccessSettings {
    pub issuer: String,
    pub backchannel: String,
    pub client_ids: Vec<String>,
    pub authzdesk_url: String,
    pub authzdesk_key_file: String,
    pub tenant: String,
    pub approve_relation: String,
}

impl AccessSettings {
    /// 環境から読む。書く口の設定が無ければ `None`。
    pub fn from_env() -> Result<Option<Self>, String> {
        Self::read(|name| std::env::var(name).ok())
    }

    /// 名から値を引く関数で読む（空の値は、無いのと同じ）。
    pub fn read(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let get = |name: &str| get(name).filter(|v| !v.is_empty());
        let missing: Vec<&str> = REQUIRED
            .into_iter()
            .filter(|name| get(name).is_none())
            .collect();
        if missing.len() == REQUIRED.len() {
            return Ok(None);
        }
        if !missing.is_empty() {
            return Err(format!(
                "書く口の設定が欠けている（{} が無い。{} は、全て書くか、全て書かない）",
                missing.join("・"),
                REQUIRED.join("・")
            ));
        }
        let need = |name: &str| get(name).expect("上で在ると見た");
        let issuer = need("GLOSSARY_SERVER_OIDC_ISSUER");
        if !(issuer.starts_with("http://") || issuer.starts_with("https://")) {
            return Err(format!(
                "GLOSSARY_SERVER_OIDC_ISSUER は http:// か https:// で始める（{issuer}）"
            ));
        }
        let backchannel = get("GLOSSARY_SERVER_OIDC_BACKCHANNEL").unwrap_or_else(|| issuer.clone());
        let authzdesk_url = need("GLOSSARY_SERVER_AUTHZDESK_URL");
        // server は TLS を持たない（手元の IdP と authzdesk は、同じ host の中の http:// だけ）。
        for (name, value) in [
            ("GLOSSARY_SERVER_OIDC_BACKCHANNEL", &backchannel),
            ("GLOSSARY_SERVER_AUTHZDESK_URL", &authzdesk_url),
        ] {
            if !value.starts_with("http://") {
                return Err(format!(
                    "{name} は http:// で始める（{value}。server は TLS で繋がない）"
                ));
            }
        }
        let client_ids: Vec<String> = need("GLOSSARY_SERVER_OIDC_CLIENT_IDS")
            .split(',')
            .map(|id| id.trim().to_owned())
            .collect();
        if client_ids
            .iter()
            .any(|id| id.is_empty() || id.contains(char::is_whitespace))
        {
            return Err(
                "GLOSSARY_SERVER_OIDC_CLIENT_IDS は、app client の id を , で並べる（空の id・空白は書けない）"
                    .to_owned(),
            );
        }
        let tenant =
            get("GLOSSARY_SERVER_AUTHZDESK_TENANT").unwrap_or_else(|| DEFAULT_TENANT.to_owned());
        let segment = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        };
        if !tenant
            .split_once('/')
            .is_some_and(|(app, group)| segment(app) && segment(group))
        {
            return Err(format!(
                "GLOSSARY_SERVER_AUTHZDESK_TENANT は <使い手>/<組> の形（英小文字・数字・-）で書く（{tenant}）"
            ));
        }
        let approve_relation = get("GLOSSARY_SERVER_APPROVE_RELATION")
            .unwrap_or_else(|| DEFAULT_APPROVE_RELATION.to_owned());
        // 固めた authzdesk の定義が知らない関係は、authzdesk が断る（全ての判定が 503 になる）ので、起きる時に止める。
        let relations = Relation::values();
        if !relations.contains(&approve_relation.as_str()) {
            return Err(format!(
                "GLOSSARY_SERVER_APPROVE_RELATION は、固めた authzdesk の定義に在る関係（{}）で書く（{approve_relation}）",
                relations.join("・")
            ));
        }
        Ok(Some(Self {
            issuer,
            backchannel,
            client_ids,
            authzdesk_url,
            authzdesk_key_file: need("GLOSSARY_SERVER_AUTHZDESK_KEY_FILE"),
            tenant,
            approve_relation,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: [(&str, &str); 4] = [
        ("GLOSSARY_SERVER_OIDC_ISSUER", "http://127.0.0.1:8814/pool"),
        ("GLOSSARY_SERVER_OIDC_CLIENT_IDS", "cli, view"),
        ("GLOSSARY_SERVER_AUTHZDESK_URL", "http://127.0.0.1:8805"),
        ("GLOSSARY_SERVER_AUTHZDESK_KEY_FILE", "/run/key"),
    ];

    fn read(pairs: &[(&str, &str)]) -> Result<Option<AccessSettings>, String> {
        AccessSettings::read(|name| {
            pairs
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| (*v).to_owned())
        })
    }

    fn with(extra: &[(&'static str, &'static str)]) -> Vec<(&'static str, &'static str)> {
        let mut pairs: Vec<_> = FULL
            .into_iter()
            .filter(|(n, _)| !extra.iter().any(|(e, _)| e == n))
            .collect();
        pairs.extend_from_slice(extra);
        pairs
    }

    #[test]
    fn 何も書かなければ書く口は無い() {
        assert_eq!(read(&[]), Ok(None));
        // 空の値は、無いのと同じ。既定の在る物だけを書いても、書く口は無い。
        assert_eq!(read(&[("GLOSSARY_SERVER_OIDC_ISSUER", "")]), Ok(None));
        assert_eq!(
            read(&[("GLOSSARY_SERVER_APPROVE_RELATION", "can_edit")]),
            Ok(None)
        );
    }

    #[test]
    fn 全て書けば既定を足して読む() {
        let s = read(&FULL).unwrap().unwrap();
        assert_eq!(s.issuer, "http://127.0.0.1:8814/pool");
        assert_eq!(s.backchannel, s.issuer);
        assert_eq!(s.client_ids, ["cli", "view"]);
        assert_eq!(s.tenant, DEFAULT_TENANT);
        assert_eq!(s.approve_relation, DEFAULT_APPROVE_RELATION);
        let s = read(&with(&[
            (
                "GLOSSARY_SERVER_OIDC_BACKCHANNEL",
                "http://idp.box:4566/pool",
            ),
            ("GLOSSARY_SERVER_AUTHZDESK_TENANT", "glossary/team-a"),
            ("GLOSSARY_SERVER_APPROVE_RELATION", "can_edit"),
        ]))
        .unwrap()
        .unwrap();
        assert_eq!(s.backchannel, "http://idp.box:4566/pool");
        assert_eq!(s.tenant, "glossary/team-a");
        assert_eq!(s.approve_relation, "can_edit");
    }

    #[test]
    fn 欠けた設定と合わない値を断る() {
        let error = read(&FULL[..2]).unwrap_err();
        assert!(error.contains("GLOSSARY_SERVER_AUTHZDESK_URL"), "{error}");
        assert!(
            error.contains("GLOSSARY_SERVER_AUTHZDESK_KEY_FILE"),
            "{error}"
        );
        for bad in [
            ("GLOSSARY_SERVER_OIDC_ISSUER", "127.0.0.1:8814/pool"),
            // issuer が https でも、server が行く頭は http:// で書く。
            ("GLOSSARY_SERVER_OIDC_ISSUER", "https://idp.example/pool"),
            ("GLOSSARY_SERVER_AUTHZDESK_URL", "https://authzdesk.example"),
            ("GLOSSARY_SERVER_OIDC_CLIENT_IDS", "cli,,view"),
            ("GLOSSARY_SERVER_OIDC_CLIENT_IDS", "cli view"),
            ("GLOSSARY_SERVER_AUTHZDESK_TENANT", "glossary"),
            ("GLOSSARY_SERVER_AUTHZDESK_TENANT", "a/b/c"),
            ("GLOSSARY_SERVER_APPROVE_RELATION", "manage"),
            ("GLOSSARY_SERVER_APPROVE_RELATION", "can_"),
            // 固めた authzdesk の定義に無い関係（authzdesk に足されたら、定義のバージョンを上げてから書く）。
            ("GLOSSARY_SERVER_APPROVE_RELATION", "can_approve"),
        ] {
            assert!(read(&with(&[bad])).is_err(), "{bad:?}");
        }
        // issuer が https でも、backchannel を http:// で書けば読める。
        assert!(
            read(&with(&[
                ("GLOSSARY_SERVER_OIDC_ISSUER", "https://idp.example/pool"),
                (
                    "GLOSSARY_SERVER_OIDC_BACKCHANNEL",
                    "http://idp.box:4566/pool"
                ),
            ]))
            .unwrap()
            .is_some()
        );
    }
}
