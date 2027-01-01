//! 人の token の確かめ（IdP の access token）。authzdesk の確かめ（authzdesk の `oidc.rs`）と同じ決まり。
//!
//! - 署名は RS256 だけ（token の頭の `alg` に従わない）・`iss` が issuer と字で同じ・期限（時計のずれは [`LEEWAY`] まで許す）・
//!   `token_use` が `access`・`client_id` が受ける app client の一覧に在る・`sub` が `client_id` と違う（機械の token を断る）。
//! - 公開鍵（JWKS）は覚え、知らない `kid` の時だけ取り直す（[`JWKS_REFETCH`] に 1 度まで）。覚えた鍵が在る間は、
//!   IdP が止まっていても、出ている token を確かめられる。
//! - JWKS の道は discovery（`<backchannel>/.well-known/openid-configuration`）から引き、頭を backchannel に読み替える
//!   （container の中からは、issuer の名（host の口）が自分を指すため）。
use std::collections::HashMap;
use std::time::{Duration, Instant};

use base64::Engine as _;
use rsa::signature::Verifier as _;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::Mutex;

/// 期限の時計のずれの許し。
pub const LEEWAY: Duration = Duration::from_secs(60);
/// 知らない `kid` で JWKS を取り直す間合いの下限。
pub const JWKS_REFETCH: Duration = Duration::from_secs(60);

/// token の主体（確かめた後の人）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    /// IdP の利用者の id。
    pub sub: String,
    /// IdP の利用者の名（token の `username`。無ければ sub）。
    pub username: String,
    /// token の発行元（`iss`）。
    pub issuer: String,
}

impl Caller {
    /// authzdesk に訊く主体の字（`user:idp/<sub>`）。
    pub fn subject(&self) -> String {
        format!("user:idp/{}", self.sub)
    }
}

/// token を通さない訳。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Denied {
    /// token が受けられない（訳）。
    Rejected(String),
    /// IdP に届かない・答えが読めないので、確かめられない（訳）。
    Unavailable(String),
}

fn rejected(why: impl Into<String>) -> Denied {
    Denied::Rejected(why.into())
}

fn unavailable(why: impl Into<String>) -> Denied {
    Denied::Unavailable(why.into())
}

/// discovery の答え（使う欄だけ）。
#[derive(Deserialize)]
struct Discovery {
    jwks_uri: Option<String>,
}

/// 覚えた JWKS。
#[derive(Default)]
struct Jwks {
    keys: HashMap<String, rsa::PublicKey>,
    loaded: bool,
    /// 知らない kid で取り直した時刻。
    refetched_at: Option<Instant>,
}

/// token を確かめる係。
pub struct Verifier {
    issuer: String,
    backchannel: String,
    client_ids: Vec<String>,
    http: reqwest::Client,
    /// discovery から引いた JWKS の道（引けたら覚える。引けなければ、次の要求でまた引く）。
    jwks_url: Mutex<Option<String>>,
    jwks: Mutex<Jwks>,
}

impl std::fmt::Debug for Verifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Verifier")
            .field("issuer", &self.issuer)
            .finish_non_exhaustive()
    }
}

/// `scheme://authority` と、その後ろ（path から）に分ける。
fn split_origin(url: &str) -> Option<(&str, &str)> {
    let after = url.find("://")? + 3;
    Some(match url[after..].find('/') {
        Some(i) => url.split_at(after + i),
        None => (url, ""),
    })
}

impl Verifier {
    /// `timeout` は、IdP への 1 度の要求（つなぐ・送る・読み終える）の上限。
    pub fn new(
        issuer: &str,
        backchannel: &str,
        client_ids: &[String],
        timeout: Duration,
    ) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .timeout(timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| format!("IdP に行く HTTP の client を作れない: {e}"))?;
        Ok(Self {
            issuer: issuer.to_owned(),
            backchannel: backchannel.to_owned(),
            client_ids: client_ids.to_vec(),
            http,
            jwks_url: Mutex::new(None),
            jwks: Mutex::new(Jwks::default()),
        })
    }

    /// discovery が返した道を、backchannel の頭に読み替える（issuer の頭なら issuer の所を、issuer と同じ origin の道なら
    /// origin を替える。別の origin の道は替えない）。
    fn backchannel_url(&self, url: &str) -> String {
        if let Some(rest) = url.strip_prefix(&self.issuer)
            && (rest.is_empty() || rest.starts_with('/') || rest.starts_with('?'))
        {
            return format!("{}{rest}", self.backchannel);
        }
        match (
            split_origin(url),
            split_origin(&self.issuer),
            split_origin(&self.backchannel),
        ) {
            (Some((from, path)), Some((issuer, _)), Some((origin, _))) if from == issuer => {
                format!("{origin}{path}")
            }
            _ => url.to_owned(),
        }
    }

    /// JWKS の道を discovery から引く。
    async fn jwks_url(&self) -> Result<String, Denied> {
        let mut held = self.jwks_url.lock().await;
        if let Some(url) = held.as_ref() {
            return Ok(url.clone());
        }
        let url = format!("{}/.well-known/openid-configuration", self.backchannel);
        let response = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(|e| unavailable(format!("IdP の discovery に届かない（{url}）: {e}")))?;
        if !response.status().is_success() {
            return Err(unavailable(format!(
                "IdP の discovery が {} を返した（{url}）",
                response.status()
            )));
        }
        let discovery: Discovery = response
            .json()
            .await
            .map_err(|e| unavailable(format!("IdP の discovery を読めない: {e}")))?;
        let jwks = discovery
            .jwks_uri
            .unwrap_or_else(|| format!("{}/.well-known/jwks.json", self.issuer));
        let jwks = self.backchannel_url(&jwks);
        *held = Some(jwks.clone());
        Ok(jwks)
    }

    /// JWKS を読む（RS256 の署名の鍵だけ）。
    async fn fetch_jwks(&self, url: &str) -> Result<HashMap<String, rsa::PublicKey>, Denied> {
        let response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|e| unavailable(format!("IdP の JWKS に届かない: {e}")))?;
        if !response.status().is_success() {
            return Err(unavailable(format!(
                "IdP の JWKS が {} を返した",
                response.status()
            )));
        }
        let jwks: Value = response
            .json()
            .await
            .map_err(|e| unavailable(format!("IdP の JWKS を読めない: {e}")))?;
        let mut keys = HashMap::new();
        for key in jwks["keys"].as_array().into_iter().flatten() {
            let field = |name: &str| key[name].as_str();
            if field("kty") != Some("RSA")
                || field("use").is_some_and(|u| u != "sig")
                || field("alg").is_some_and(|a| a != "RS256")
            {
                continue;
            }
            let (Some(kid), Some(n), Some(e)) = (field("kid"), field("n"), field("e")) else {
                continue;
            };
            let (Ok(n), Ok(e)) = (decode(n), decode(e)) else {
                continue;
            };
            let public = rsa::PublicKey::new(
                rsa::BoxedUint::from_be_slice_vartime(&n),
                rsa::BoxedUint::from_be_slice_vartime(&e),
            );
            match public {
                Ok(public) => {
                    keys.insert(kid.to_owned(), public);
                }
                Err(e) => tracing::warn!(kid, error = %e, "cannot read a JWKS key (skipped)"),
            }
        }
        Ok(keys)
    }

    /// kid の鍵。覚えた JWKS に無ければ、間合いの内に 1 度だけ取り直す。
    async fn key(&self, kid: &str) -> Result<Option<rsa::PublicKey>, Denied> {
        let url = self.jwks_url().await?;
        let mut jwks = self.jwks.lock().await;
        if !jwks.loaded {
            jwks.keys = self.fetch_jwks(&url).await?;
            jwks.loaded = true;
        }
        if let Some(key) = jwks.keys.get(kid) {
            return Ok(Some(key.clone()));
        }
        if jwks
            .refetched_at
            .is_none_or(|at| at.elapsed() >= JWKS_REFETCH)
        {
            jwks.refetched_at = Some(Instant::now());
            tracing::info!(kid, "unknown kid: fetching JWKS again");
            jwks.keys = self.fetch_jwks(&url).await?;
        }
        Ok(jwks.keys.get(kid).cloned())
    }

    /// access token を確かめ、主体を返す。
    pub async fn verify(&self, token: &str) -> Result<Caller, Denied> {
        let parts: Vec<&str> = token.split('.').collect();
        let [head, body, signature] = parts.as_slice() else {
            return Err(rejected("token の形でない"));
        };
        let header: Value = decode(head)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or_else(|| rejected("token の頭を読めない"))?;
        // 受ける算法は RS256 だけ（頭の alg に従って none・HS256 で確かめることはしない）。
        if header["alg"] != "RS256" {
            return Err(rejected("署名の算法は RS256 だけを受ける"));
        }
        let kid = header["kid"]
            .as_str()
            .ok_or_else(|| rejected("token の頭に kid が無い"))?;
        let key = self
            .key(kid)
            .await?
            .ok_or_else(|| rejected("IdP の公開鍵に無い鍵で署名されている"))?;
        let signature = decode(signature)
            .ok()
            .and_then(|b| rsa::pkcs1v15::Signature::try_from(b.as_slice()).ok())
            .ok_or_else(|| rejected("token の署名を読めない"))?;
        rsa::pkcs1v15::VerifyingKey::<sha2::Sha256>::new(key)
            .verify(format!("{head}.{body}").as_bytes(), &signature)
            .map_err(|_| rejected("token の署名が合わない"))?;
        let claims: Value = decode(body)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .ok_or_else(|| rejected("token の中身を読めない"))?;
        self.check_claims(&claims)
    }

    /// token の中身の決まり。
    fn check_claims(&self, claims: &Value) -> Result<Caller, Denied> {
        if claims["iss"].as_str() != Some(self.issuer.as_str()) {
            return Err(rejected("token の発行元（iss）が違う"));
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
        let leeway = i64::try_from(LEEWAY.as_secs()).unwrap_or(i64::MAX);
        match claims["exp"].as_i64() {
            Some(exp) if exp.saturating_add(leeway) >= now => {}
            Some(_) => return Err(rejected("token の期限が切れている")),
            None => return Err(rejected("token に期限が無い")),
        }
        // まだ効かない token（nbf）・先の時刻に出した token（iat）を断る（時計のずれは同じだけ許す）。
        for (name, why) in [
            ("nbf", "token がまだ効かない（nbf）"),
            ("iat", "token の出した時刻が先（iat）"),
        ] {
            if claims[name]
                .as_i64()
                .is_some_and(|t| t > now.saturating_add(leeway))
            {
                return Err(rejected(why));
            }
        }
        if claims["token_use"] != "access" {
            return Err(rejected("access token でない（ID token は受けない）"));
        }
        let client = claims["client_id"]
            .as_str()
            .filter(|id| self.client_ids.iter().any(|known| known == id))
            .ok_or_else(|| rejected("受けない app client の token"))?;
        let sub = claims["sub"]
            .as_str()
            .ok_or_else(|| rejected("token に sub が無い"))?;
        if sub == client {
            return Err(rejected("機械の token（sub が client）は受けない"));
        }
        let shape = !sub.is_empty()
            && sub.len() <= 255
            && sub
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._@+-".contains(&b));
        if !shape {
            return Err(rejected("token の sub の形が違う"));
        }
        // 利用者の名の無い token は受けない。自分の提案を承認できない決まりは、IdP を作り直して sub が替わっても
        // 名が残ることに依る（名の代わりに sub を使うと、作り直しの後に守りが黙って弱まる）。
        let username = claims["username"]
            .as_str()
            .filter(|n| !n.is_empty() && n.len() <= 255)
            .ok_or_else(|| rejected("token に username が無い"))?
            .to_owned();
        Ok(Caller {
            sub: sub.to_owned(),
            username,
            issuer: self.issuer.clone(),
        })
    }
}

fn decode(part: &str) -> Result<Vec<u8>, base64::DecodeError> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(part)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verifier(issuer: &str, backchannel: &str) -> Verifier {
        Verifier::new(
            issuer,
            backchannel,
            &["client".to_owned()],
            Duration::from_secs(1),
        )
        .unwrap()
    }

    #[test]
    fn 読み替えるのは_issuer_と同じ_origin_の道だけ() {
        let v = verifier("http://127.0.0.1:8814/pool", "http://idp.box:4566/pool");
        // issuer の頭で始まる道は、issuer の所を backchannel に替える。
        assert_eq!(
            v.backchannel_url("http://127.0.0.1:8814/pool/.well-known/jwks.json"),
            "http://idp.box:4566/pool/.well-known/jwks.json"
        );
        // issuer と同じ origin の、ほかの path の道は、origin だけを替える。
        assert_eq!(
            v.backchannel_url("http://127.0.0.1:8814/keys"),
            "http://idp.box:4566/keys"
        );
        // 別の origin の道は替えない。
        for other in [
            "https://idp.example/pool/.well-known/jwks.json",
            "http://127.0.0.1:8815/pool/.well-known/jwks.json",
            "https://127.0.0.1:8814/pool/.well-known/jwks.json",
        ] {
            assert_eq!(v.backchannel_url(other), other);
        }
    }
}
