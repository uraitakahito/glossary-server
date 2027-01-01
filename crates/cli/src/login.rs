//! サインイン（OIDC の認可 code + PKCE。secret を持たない public の client）。
//!
//! 1. IdP の discovery（`<issuer>/.well-known/openid-configuration`）から、認可の道と token の道を引く。
//! 2. `127.0.0.1` の決まった口で、戻り（`/callback`。送った `state` の付いた物）を 1 度だけ待つ。口が塞がっていれば、ほかの口へ逃げずに止まる
//!    （戻り先の URL は IdP の app client に字で登録してあるので、口が違うと IdP が断る）。
//! 3. 利用者が browser で IdP にサインインする（CLI は password に触れない）。
//! 4. 戻りの code を、PKCE の verifier と一緒に token の道へ送り、access token を受け取る。
use std::fmt::Write as _;
use std::time::Duration;

use base64::Engine as _;
use serde::Deserialize;
use sha2::Digest as _;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// 戻りを待つ既定の口（IdP の app client に登録する戻り先は `http://127.0.0.1:8827/callback`）。
pub const DEFAULT_PORT: u16 = 8827;
/// 戻りの道。
pub const CALLBACK_PATH: &str = "/callback";
/// 戻りを待つ既定の長さ。
pub const DEFAULT_WAIT: Duration = Duration::from_secs(300);
/// IdP への 1 度の問いの上限。
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
/// 戻りの要求の頭（request line と header）の上限。
const HEAD_LIMIT: usize = 8 * 1024;
/// 戻りの要求の頭を読み終えるまでの上限（繋いだまま黙る相手に、待ちを塞がせない）。
const HEAD_TIMEOUT: Duration = Duration::from_secs(5);

/// サインインの引数。
#[derive(Debug, Clone)]
pub struct Options {
    /// IdP の issuer（token の `iss`）。
    pub issuer: String,
    /// CLI の app client の id。
    pub client_id: String,
    /// 戻りを待つ口（0 なら空いた口。試験のため）。
    pub port: u16,
    /// 戻りを待つ長さ。
    pub wait: Duration,
}

/// 受け取った token。
#[derive(Debug)]
pub struct Tokens {
    pub access_token: String,
    /// 切れるまでの秒。
    pub expires_in: u64,
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
}

#[derive(Deserialize)]
struct TokenReply {
    access_token: String,
    expires_in: Option<u64>,
}

/// URL の中に置けない字を `%XX` にする。
pub fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// `%XX` と `+` を戻す。形が違えば `None`。
fn decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' => {
                let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 2;
            }
            other => out.push(other),
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// `a=b&c=d` の形にする。
fn form(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{}={}", encode(key), encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// query から、名の値を引く。
fn param(query: &str, name: &str) -> Option<String> {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(key, _)| *key == name)
        .and_then(|(_, value)| decode(value))
}

/// IdP の返した字を、terminal に出せる短い字にする（英数字と `_`・`-`・`.` だけ。64 字まで）。
fn tame(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || "_-.".contains(*c))
        .take(64)
        .collect()
}

fn random(len: usize) -> Result<String, String> {
    let mut bytes = vec![0u8; len];
    getrandom::fill(&mut bytes).map_err(|e| format!("乱数を作れない: {e}"))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

/// PKCE の challenge（verifier の SHA-256 を base64url にした物）。
pub fn challenge(verifier: &str) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(sha2::Sha256::digest(verifier.as_bytes()).as_slice())
}

/// 戻りを受けた結果。
enum Seen {
    /// 戻り（code か、断りの訳）。
    Callback(Result<String, String>),
    /// 戻りでない要求（favicon・state の合わない戻りなど）。待ち続ける。
    Other,
}

const PAGE_OK: &str = "サインインできました。この tab を閉じて、terminal に戻ってください。";
const PAGE_NG: &str = "サインインできませんでした。terminal を見てください。";

async fn answer(stream: &mut TcpStream, status: &str, text: &str) {
    let body = format!(
        "<!doctype html><html lang=\"ja\"><meta charset=\"utf-8\"><title>glossary login</title><p>{text}</p></html>"
    );
    let head = format!(
        "HTTP/1.1 {status}\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\ncache-control: no-store\r\nconnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// 要求の頭を読む（`\r\n\r\n` まで）。長すぎる・黙る・切れた相手は `None`。
async fn head(stream: &mut TcpStream) -> Option<String> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 1024];
    let read = async {
        loop {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                return None;
            }
            bytes.extend_from_slice(&chunk[..n]);
            if bytes.windows(4).any(|w| w == b"\r\n\r\n") {
                return Some(());
            }
            if bytes.len() > HEAD_LIMIT {
                return None;
            }
        }
    };
    tokio::time::timeout(HEAD_TIMEOUT, read).await.ok()??;
    String::from_utf8(bytes).ok()
}

/// 繋いできた相手 1 つに答える。
async fn serve(stream: &mut TcpStream, port: u16, state: &str) -> Seen {
    let Some(head) = head(stream).await else {
        return Seen::Other;
    };
    let mut lines = head.split("\r\n");
    let mut request = lines.next().unwrap_or_default().split(' ');
    let (method, target) = (
        request.next().unwrap_or_default(),
        request.next().unwrap_or_default(),
    );
    // Host は、自分の口の 127.0.0.1 か localhost だけ（ほかの名でこの口に来た browser の要求を受けない）。
    let host = lines
        .filter_map(|line| line.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("host"))
        .map(|(_, value)| value.trim().to_ascii_lowercase());
    let known = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if method != "GET" || path != CALLBACK_PATH || !host.is_some_and(|h| known.contains(&h)) {
        answer(stream, "404 Not Found", "ここには何もありません。").await;
        return Seen::Other;
    }
    // 先に state を照らす（IdP は、断りの戻りにも state を付ける）。合わない戻りは、IdP の戻りでないので、
    // 受けずに待ち続ける（browser で開いたほかのページが、この口を打つだけでサインインを止められないように）。
    if param(query, "state").as_deref() != Some(state) {
        answer(stream, "400 Bad Request", PAGE_NG).await;
        return Seen::Other;
    }
    let result = if let Some(error) = param(query, "error") {
        Err(format!("IdP がサインインを断った: {}", tame(&error)))
    } else {
        param(query, "code")
            .filter(|code| !code.is_empty())
            .ok_or_else(|| "戻りに code が無い".to_owned())
    };
    match &result {
        Ok(_) => answer(stream, "200 OK", PAGE_OK).await,
        Err(_) => answer(stream, "400 Bad Request", PAGE_NG).await,
    }
    Seen::Callback(result)
}

/// 戻りを 1 度受けるまで待ち、code を返す。受けたら口を閉じる。
async fn receive(
    listener: TcpListener,
    port: u16,
    state: &str,
    wait: Duration,
) -> Result<String, String> {
    let accept = async {
        loop {
            let (mut stream, _) = listener
                .accept()
                .await
                .map_err(|e| format!("戻りを受けられない: {e}"))?;
            if let Seen::Callback(result) = serve(&mut stream, port, state).await {
                return result;
            }
        }
    };
    tokio::time::timeout(wait, accept).await.map_err(|_| {
        format!(
            "{} 秒の内に戻りが来なかった（もう 1 度 glossary login を打つ）",
            wait.as_secs()
        )
    })?
}

/// サインインして、token を受け取る。`say` は途中の知らせ、`open` は browser を開く手（開かなければ何もしない）。
pub async fn login(
    options: &Options,
    say: &(dyn Fn(&str) + Send + Sync),
    open: &(dyn Fn(&str) -> Result<(), String> + Send + Sync),
) -> Result<Tokens, String> {
    let issuer = options.issuer.trim_end_matches('/');
    let http = reqwest::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("HTTP の client を作れない: {e}"))?;
    let unreached =
        |e: reqwest::Error| format!("IdP（{issuer}）に届かない（--issuer を見る）: {e}");
    let discovery: Discovery = http
        .get(format!("{issuer}/.well-known/openid-configuration"))
        .send()
        .await
        .map_err(unreached)?
        .error_for_status()
        .map_err(unreached)?
        .json()
        .await
        .map_err(|_| format!("IdP（{issuer}）の discovery を読めない"))?;
    if discovery.issuer.trim_end_matches('/') != issuer {
        return Err(format!(
            "IdP の discovery の issuer（{}）が、--issuer（{issuer}）と違う",
            tame(&discovery.issuer)
        ));
    }

    // browser を開く前に口を取る。塞がっていれば、ほかの口へ逃げない。
    let listener = TcpListener::bind(("127.0.0.1", options.port))
        .await
        .map_err(|e| {
            format!(
                "戻りを待つ口 127.0.0.1:{} を開けない（{e}）。ほかの glossary login が動いていないかを見る。\
                 口を替えるなら --port（IdP の app client の戻り先も、同じ字に替える要がある）",
                options.port
            )
        })?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("口を読めない: {e}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}{CALLBACK_PATH}");

    let verifier = random(32)?;
    let state = random(16)?;
    let query = form(&[
        ("response_type", "code"),
        ("client_id", &options.client_id),
        ("redirect_uri", &redirect_uri),
        ("scope", "openid"),
        ("state", &state),
        ("code_challenge", &challenge(&verifier)),
        ("code_challenge_method", "S256"),
    ]);
    let joint = if discovery.authorization_endpoint.contains('?') {
        '&'
    } else {
        '?'
    };
    let url = format!("{}{joint}{query}", discovery.authorization_endpoint);
    say(&format!(
        "browser で IdP にサインインする（開かなければ、この URL を browser で開く）:\n  {url}\n戻り（{redirect_uri}）を待っている…"
    ));
    if let Err(e) = open(&url) {
        say(&format!(
            "browser を開けなかった（{e}）。上の URL を browser で開く"
        ));
    }

    let code = receive(listener, port, &state, options.wait).await?;

    let refused = |e: reqwest::Error| format!("IdP の token の道に届かない: {e}");
    let response = http
        .post(&discovery.token_endpoint)
        .header("content-type", "application/x-www-form-urlencoded")
        .body(form(&[
            ("grant_type", "authorization_code"),
            ("client_id", &options.client_id),
            ("code", &code),
            ("redirect_uri", &redirect_uri),
            ("code_verifier", &verifier),
        ]))
        .send()
        .await
        .map_err(refused)?;
    let status = response.status();
    if !status.is_success() {
        let reason = response
            .json::<serde_json::Value>()
            .await
            .ok()
            .and_then(|body| body["error"].as_str().map(tame))
            .unwrap_or_default();
        return Err(format!(
            "IdP が code を token に替えなかった（{} {reason}）",
            status.as_u16()
        ));
    }
    let reply: TokenReply = response
        .json()
        .await
        .map_err(|_| "IdP の token の答えを読めない".to_owned())?;
    Ok(Tokens {
        access_token: reply.access_token,
        expires_in: reply.expires_in.unwrap_or(3600),
    })
}

/// 手元の browser で URL を開く（macOS は `open`、ほかは `xdg-open`）。tokio の runtime の中で呼ぶ
/// （起こした process の後始末は tokio がする）。
pub fn open_browser(url: &str) -> Result<(), String> {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    tokio::process::Command::new(program)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("{program}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_の字を包み_戻す() {
        assert_eq!(
            encode("http://127.0.0.1:8827/callback"),
            "http%3A%2F%2F127.0.0.1%3A8827%2Fcallback"
        );
        assert_eq!(encode("a-b_c.d~e"), "a-b_c.d~e");
        assert_eq!(decode("a%20b+c%2F").as_deref(), Some("a b c/"));
        assert_eq!(decode("%"), None);
        assert_eq!(decode("%zz"), None);
        assert_eq!(
            param("code=abc&state=x%2Dy", "state").as_deref(),
            Some("x-y")
        );
        assert_eq!(param("code=abc", "state"), None);
    }

    #[test]
    fn pkce_の_challenge_は_rfc_7636_の例と合う() {
        // RFC 7636 の付録 B の例。
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), // gitleaks:allow
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"             // gitleaks:allow
        );
    }

    #[test]
    fn idp_の字は_短く安全な字にして出す() {
        assert_eq!(tame("access_denied"), "access_denied");
        assert_eq!(tame("<script>\u{1b}[31m x"), "script31mx");
        assert_eq!(tame(&"a".repeat(200)).len(), 64);
    }
}
