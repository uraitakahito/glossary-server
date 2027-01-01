//! 偽の IdP（同じ process の中に、127.0.0.1 の空いた port で立てる）。discovery と JWKS に答える。
//! RSA の鍵は試験の中で作る（repo に鍵を置かない）。
//!
//! issuer（token の `iss`）は [`ISSUER`]（名を引けない名）で、server が行く backchannel は偽の本当の口
//! （`http://127.0.0.1:<port>/pool`）。discovery が返す JWKS の道は issuer の頭なので、server が backchannel に
//! 読み替えなければ届かない。
//!
//! CLI の試験は [`start_direct`] で立てる: issuer が偽の本当の口（`http://127.0.0.1:<port>/pool`）で、サインインの道
//! （認可 code + PKCE の `/oauth2/authorize` と `/oauth2/token`）にも答える。
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use rsa::PrivateKey;
use rsa::signature::{SignatureEncoding, Signer};
use rsa::traits::PublicKeyParts;
use serde_json::{Value, json};
use sha2::Digest as _;

/// token の `iss`（名は引けない。server が行けば落ちる）。
pub const ISSUER: &str = "http://idp.example:4566/pool";
/// 受ける app client（CLI の物のつもり）。
pub const CLIENT_ID: &str = "glossary-test-cli";
/// 受ける app client の 2 つ目（画面の物のつもり）。
pub const SECOND_CLIENT_ID: &str = "glossary-test-view";

/// 試験の鍵（作るのは遅いので、試験の binary ごとに 2 つだけ作る）。
pub static KEYS: LazyLock<[PrivateKey; 2]> = LazyLock::new(|| {
    use rsa::Generate as _;
    [PrivateKey::generate(), PrivateKey::generate()]
});

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// JWT を作る（頭と中身をそのまま、RS256 で署名する）。
pub fn sign(header: &Value, claims: &Value, key: &PrivateKey) -> String {
    let input = format!(
        "{}.{}",
        b64(header.to_string().as_bytes()),
        b64(claims.to_string().as_bytes())
    );
    let signer = rsa::pkcs1v15::SigningKey::<sha2::Sha256>::new(key.clone());
    let signature = signer.sign(input.as_bytes());
    format!("{input}.{}", b64(&signature.to_vec()))
}

/// 署名の無い JWT（`alg: none`）。
pub fn unsigned(claims: &Value, kid: &str) -> String {
    format!(
        "{}.{}.",
        b64(json!({"alg": "none", "kid": kid}).to_string().as_bytes()),
        b64(claims.to_string().as_bytes())
    )
}

/// HS256 の JWT（公開鍵の n を秘密として使う、alg の取り違えの攻め）。
pub fn hs256(claims: &Value, kid: &str, key: &PrivateKey) -> String {
    let input = format!(
        "{}.{}",
        b64(json!({"alg": "HS256", "typ": "JWT", "kid": kid})
            .to_string()
            .as_bytes()),
        b64(claims.to_string().as_bytes())
    );
    let secret = key.to_public_key().n_bytes();
    format!("{input}.{}", b64(&hmac_sha256(&secret, input.as_bytes())))
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> Vec<u8> {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&sha2::Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let pad = |byte: u8| block.iter().map(|b| b ^ byte).collect::<Vec<u8>>();
    let inner = sha2::Sha256::new()
        .chain_update(pad(0x36))
        .chain_update(message)
        .finalize();
    sha2::Sha256::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize()
        .to_vec()
}

/// 今の時刻（秒）。
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

/// 受けられる access token の中身（Cognito の形）。
pub fn access_claims(sub: &str, username: &str) -> Value {
    json!({
        "sub": sub,
        "iss": ISSUER,
        "client_id": CLIENT_ID,
        "token_use": "access",
        "scope": "openid",
        "auth_time": now(),
        "iat": now(),
        "exp": now() + 3600,
        "jti": format!("jti-{}", now()),
        "username": username,
    })
}

/// 中身を、鍵 0・kid `k0` で署名する。
pub fn token(claims: &Value) -> String {
    sign(
        &json!({"alg": "RS256", "kid": "k0", "typ": "JWT"}),
        claims,
        &KEYS[0],
    )
}

/// 受けられる access token。
pub fn good_token(sub: &str, username: &str) -> String {
    token(&access_claims(sub, username))
}

/// 認可の道が出した code と、その時の要求。
struct Grant {
    challenge: String,
    redirect_uri: String,
    client_id: String,
    sub: String,
    username: String,
}

#[derive(Default)]
pub struct IdpState {
    /// token の `iss` と、discovery が返す道の頭。
    issuer: String,
    /// 認可の道でサインインする人（sub と利用者の名）。無ければ、認可の道は 401。
    user: Mutex<Option<(String, String)>>,
    /// 出した code（1 度使えば消える）。
    grants: Mutex<HashMap<String, Grant>>,
    /// 認可の道が受けた query（試験が、PKCE の引数を見る）。
    authorize_requests: Mutex<Vec<HashMap<String, String>>>,
    /// JWKS に出す鍵（kid と、KEYS の番号）。
    published: Mutex<Vec<(String, usize)>>,
    jwks_fetches: AtomicUsize,
    discovery_fetches: AtomicUsize,
    /// 真の間、どの道も 500 を返す（IdP が壊れている形）。
    broken: AtomicBool,
}

/// 立てた偽の IdP。
pub struct FakeIdp {
    /// 偽の本当の口（`http://127.0.0.1:<port>`）。
    pub origin: String,
    state: Arc<IdpState>,
}

impl FakeIdp {
    /// server が行く頭（backchannel）。
    pub fn backchannel(&self) -> String {
        format!("{}/pool", self.origin)
    }

    /// JWKS に鍵を足す（鍵の替わり）。
    pub fn publish(&self, kid: &str, key: usize) {
        self.state
            .published
            .lock()
            .unwrap()
            .push((kid.to_owned(), key));
    }

    /// 壊す・直す。
    pub fn set_broken(&self, broken: bool) {
        self.state.broken.store(broken, Ordering::SeqCst);
    }

    pub fn jwks_fetches(&self) -> usize {
        self.state.jwks_fetches.load(Ordering::SeqCst)
    }

    pub fn discovery_fetches(&self) -> usize {
        self.state.discovery_fetches.load(Ordering::SeqCst)
    }

    /// token の `iss`。
    pub fn issuer(&self) -> String {
        self.state.issuer.clone()
    }

    /// 認可の道でサインインする人を決める。
    pub fn sign_in_as(&self, sub: &str, username: &str) {
        *self.state.user.lock().unwrap() = Some((sub.to_owned(), username.to_owned()));
    }

    /// この IdP の issuer で、受けられる access token を作る。
    pub fn token_for(&self, sub: &str, username: &str) -> String {
        let mut claims = access_claims(sub, username);
        claims["iss"] = json!(self.state.issuer);
        token(&claims)
    }

    /// 認可の道が受けた query。
    pub fn authorize_requests(&self) -> Vec<HashMap<String, String>> {
        self.state.authorize_requests.lock().unwrap().clone()
    }
}

/// 偽の IdP を立てる（JWKS には鍵 0 を `k0` で出す）。
pub async fn start() -> FakeIdp {
    start_with(|_| ISSUER.to_owned()).await
}

/// issuer が偽の本当の口の IdP を立てる（CLI が、discovery とサインインの道に直に行く）。
pub async fn start_direct() -> FakeIdp {
    start_with(|origin| format!("{origin}/pool")).await
}

async fn start_with(issuer: impl FnOnce(&str) -> String) -> FakeIdp {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let state = Arc::new(IdpState {
        issuer: issuer(&origin),
        ..IdpState::default()
    });
    state.published.lock().unwrap().push(("k0".to_owned(), 0));
    let router = Router::new()
        .route("/pool/.well-known/openid-configuration", get(discovery))
        .route("/pool/.well-known/jwks.json", get(jwks))
        .route("/pool/oauth2/authorize", get(authorize))
        .route("/pool/oauth2/token", post(exchange))
        .with_state(state.clone());
    tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    FakeIdp { origin, state }
}

/// `a=b&c=d` を読む（`%XX` と `+` を戻す）。
pub fn pairs(raw: &str) -> HashMap<String, String> {
    fn decode(value: &str) -> String {
        let bytes = value.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'+' => out.push(b' '),
                b'%' if i + 2 < bytes.len() => {
                    let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
                    out.push(u8::from_str_radix(hex, 16).unwrap());
                    i += 2;
                }
                other => out.push(other),
            }
            i += 1;
        }
        String::from_utf8(out).unwrap()
    }
    raw.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(key), decode(value))
        })
        .collect()
}

fn refuse(status: StatusCode, code: &str) -> Response {
    (
        status,
        [("content-type", "application/json")],
        json!({ "error": code }).to_string(),
    )
        .into_response()
}

/// 認可の道: サインインする人が決まっていれば、code を作って戻り先へ送る（画面は出さない）。
async fn authorize(
    State(state): State<Arc<IdpState>>,
    axum::extract::RawQuery(query): axum::extract::RawQuery,
) -> Response {
    let query = pairs(&query.unwrap_or_default());
    state.authorize_requests.lock().unwrap().push(query.clone());
    let want = |name: &str| query.get(name).cloned().unwrap_or_default();
    let Some((sub, username)) = state.user.lock().unwrap().clone() else {
        return refuse(StatusCode::UNAUTHORIZED, "login_required");
    };
    if want("response_type") != "code"
        || want("code_challenge_method") != "S256"
        || want("code_challenge").is_empty()
        || want("scope") != "openid"
        || ![CLIENT_ID, SECOND_CLIENT_ID].contains(&want("client_id").as_str())
    {
        return refuse(StatusCode::BAD_REQUEST, "invalid_request");
    }
    let mut grants = state.grants.lock().unwrap();
    let code = format!("code-{}", grants.len() + 1);
    grants.insert(
        code.clone(),
        Grant {
            challenge: want("code_challenge"),
            redirect_uri: want("redirect_uri"),
            client_id: want("client_id"),
            sub,
            username,
        },
    );
    let location = format!(
        "{}?code={code}&state={}",
        want("redirect_uri"),
        want("state")
    );
    (StatusCode::FOUND, [("location", location)]).into_response()
}

/// token の道: code と、PKCE の verifier（challenge の元）を確かめて、access token を出す。
async fn exchange(State(state): State<Arc<IdpState>>, body: String) -> Response {
    let form = pairs(&body);
    let want = |name: &str| form.get(name).cloned().unwrap_or_default();
    if want("grant_type") != "authorization_code" {
        return refuse(StatusCode::BAD_REQUEST, "unsupported_grant_type");
    }
    let Some(grant) = state.grants.lock().unwrap().remove(&want("code")) else {
        return refuse(StatusCode::BAD_REQUEST, "invalid_grant");
    };
    let challenge = b64(&sha2::Sha256::digest(want("code_verifier").as_bytes()));
    if challenge != grant.challenge
        || want("redirect_uri") != grant.redirect_uri
        || want("client_id") != grant.client_id
    {
        return refuse(StatusCode::BAD_REQUEST, "invalid_grant");
    }
    let mut claims = access_claims(&grant.sub, &grant.username);
    claims["iss"] = json!(state.issuer);
    claims["client_id"] = json!(grant.client_id);
    reply(json!({
        "access_token": token(&claims),
        "token_type": "Bearer",
        "expires_in": 3600,
    }))
}

fn reply(value: Value) -> Response {
    ([("content-type", "application/json")], value.to_string()).into_response()
}

async fn discovery(State(state): State<Arc<IdpState>>) -> Response {
    state.discovery_fetches.fetch_add(1, Ordering::SeqCst);
    if state.broken.load(Ordering::SeqCst) {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let issuer = &state.issuer;
    reply(json!({
        "issuer": issuer,
        "authorization_endpoint": format!("{issuer}/oauth2/authorize"),
        "token_endpoint": format!("{issuer}/oauth2/token"),
        "jwks_uri": format!("{issuer}/.well-known/jwks.json"),
    }))
}

async fn jwks(State(state): State<Arc<IdpState>>) -> Response {
    state.jwks_fetches.fetch_add(1, Ordering::SeqCst);
    if state.broken.load(Ordering::SeqCst) {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let keys: Vec<Value> = state
        .published
        .lock()
        .unwrap()
        .iter()
        .map(|(kid, i)| {
            let public = KEYS[*i].to_public_key();
            json!({
                "kty": "RSA",
                "kid": kid,
                "use": "sig",
                "alg": "RS256",
                "n": b64(&public.n_bytes()),
                "e": b64(&public.e_bytes()),
            })
        })
        .collect();
    reply(json!({ "keys": keys }))
}
