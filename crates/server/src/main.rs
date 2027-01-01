//! glossary-server の server を起こす binary（image の中の /glossary-server）。
//! - DB の path は `GLOSSARY_SERVER_DB`（既定 `/data/glossary-server.db`）、待ち受ける所は `GLOSSARY_SERVER_LISTEN`（既定 `0.0.0.0:8080`）。
//! - 書く口（token の確かめと権限の判定）の設定は [`glossary_server::config`]。無ければ、読む口だけで起きる。
//!   IdP と authzdesk が止まっていても起きる（起きる時には、どちらにも行かない）。
//! - 止める合図（SIGTERM・SIGINT）で新しい問い合わせを断り、走っている物を終えてから閉じる。
//! - 副命令 `import` は、用語集 1 つを file から同じ DB に取り込んで終わる（待ち受けない。server が動いたままでも打てる）。
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use glossary_server::app;
use glossary_server::config::AccessSettings;
use glossary_server::db::Db;
use glossary_server::gate::{self, Gate};
use glossary_server::import::import;
use tokio::io::AsyncReadExt;
use tokio::signal::unix::{SignalKind, signal};

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match parse(&args) {
        Some(command) => command,
        None => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Command::Import(import) = command {
        return match run_import(import).await {
            Ok(done) => {
                println!(
                    "取り込んだ: 用語集 {}（用語 {} つ）",
                    done.glossary, done.terms
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("glossary-server import: {e}");
                ExitCode::FAILURE
            }
        };
    }
    // 色の制御字は付けない（container の log を grep で読むため。端末に出すことは無い）。
    tracing_subscriber::fmt()
        .with_target(false)
        .with_ansi(false)
        .init();
    match serve().await {
        Ok(()) => {
            tracing::info!("glossary-server stopped");
            ExitCode::SUCCESS
        }
        Err(e) => {
            tracing::error!("glossary-server: {e}");
            ExitCode::FAILURE
        }
    }
}

const USAGE: &str = "使い方:
  glossary-server
      server を起こす（GLOSSARY_SERVER_DB・GLOSSARY_SERVER_LISTEN と、書く口の GLOSSARY_SERVER_OIDC_*・GLOSSARY_SERVER_AUTHZDESK_* で決める）
  glossary-server import --glossary <名> [--display-name <表示名>] [--description <説明>] <file|->
      用語集 1 つを、用語の並びの JSON（- は標準入力）から GLOSSARY_SERVER_DB の DB に取り込む";

/// 打たれた命令。
enum Command {
    Serve,
    Import(ImportArgs),
}

struct ImportArgs {
    glossary: String,
    display_name: Option<String>,
    description: String,
    /// 読む file（`-` は標準入力）。
    source: String,
}

/// 引数を読む。読めなければ None（使い方を出す）。
fn parse(args: &[String]) -> Option<Command> {
    let Some((first, rest)) = args.split_first() else {
        return Some(Command::Serve);
    };
    if first != "import" {
        return None;
    }
    let (mut glossary, mut display_name, mut description, mut source) = (None, None, None, None);
    let mut rest = rest.iter();
    while let Some(arg) = rest.next() {
        let slot = match arg.as_str() {
            "--glossary" => &mut glossary,
            "--display-name" => &mut display_name,
            "--description" => &mut description,
            // 旗でない字は、読む file（1 つだけ）。`-` のほかに `-` で始まる字は、知らない旗。
            file if file == "-" || !file.starts_with('-') => {
                if source.replace(file.to_owned()).is_some() {
                    return None;
                }
                continue;
            }
            _ => return None,
        };
        // 同じ旗を 2 度書いたら、読まない。
        if slot.replace(rest.next()?.clone()).is_some() {
            return None;
        }
    }
    Some(Command::Import(ImportArgs {
        glossary: glossary?,
        display_name,
        description: description.unwrap_or_default(),
        source: source?,
    }))
}

/// DB の path（`GLOSSARY_SERVER_DB`。既定は image の中の置き場）。
fn db_path() -> String {
    std::env::var("GLOSSARY_SERVER_DB").unwrap_or_else(|_| "/data/glossary-server.db".to_owned())
}

/// 用語集 1 つを取り込む。表示名を書かなければ、用語集の名を使う。
async fn run_import(
    args: ImportArgs,
) -> Result<glossary_server::import::Imported, Box<dyn std::error::Error>> {
    let json = if args.source == "-" {
        let mut bytes = Vec::new();
        tokio::io::stdin().read_to_end(&mut bytes).await?;
        bytes
    } else {
        tokio::fs::read(&args.source).await?
    };
    let db = Db::open(Path::new(&db_path())).await?;
    let display_name = args.display_name.as_deref().unwrap_or(&args.glossary);
    let done = import(&db, &args.glossary, display_name, &args.description, &json).await;
    db.close().await;
    Ok(done?)
}

/// 書く口の門を、環境の設定から作る。設定が無ければ、閉じた門。
async fn open_gate() -> Result<Gate, Box<dyn std::error::Error>> {
    let Some(settings) = AccessSettings::from_env()? else {
        tracing::info!(
            "write access: closed (no GLOSSARY_SERVER_OIDC_* / GLOSSARY_SERVER_AUTHZDESK_* settings)"
        );
        return Ok(Gate::closed());
    };
    let file = &settings.authzdesk_key_file;
    let key = tokio::fs::read_to_string(file)
        .await
        .map_err(|e| format!("GLOSSARY_SERVER_AUTHZDESK_KEY_FILE（{file}）を読めない: {e}"))?;
    let key = key.trim();
    // 鍵は header に載る字だけ（空・改行や空白の混じった file を、起きる時に断る）。
    if key.is_empty() || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(
            format!("GLOSSARY_SERVER_AUTHZDESK_KEY_FILE（{file}）は、鍵を 1 行で書く").into(),
        );
    }
    tracing::info!(
        "write access: issuer={} backchannel={} clients={} authzdesk={} tenant={} approve={}",
        settings.issuer,
        settings.backchannel,
        settings.client_ids.join(","),
        settings.authzdesk_url,
        settings.tenant,
        settings.approve_relation
    );
    Ok(Gate::open(&settings, key, gate::TIMEOUT)?)
}

/// 起きて、止める合図まで受け続ける。
async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    let path = db_path();
    let listen =
        std::env::var("GLOSSARY_SERVER_LISTEN").unwrap_or_else(|_| "0.0.0.0:8080".to_owned());
    // container の中では PID 1 になる。PID 1 は、受け口を作らないと止める合図を無視するので、DB を開く前に作る。
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    let gate = Arc::new(open_gate().await?);
    let db = Arc::new(Db::open(Path::new(&path)).await?);
    let listener = tokio::net::TcpListener::bind(&listen).await?;
    // 待ち受けた所を出す（port を 0 にして空いた port を取らせた時も、取れた port が読める）。
    tracing::info!(
        "glossary-server {} listen={} db={}",
        env!("CARGO_PKG_VERSION"),
        listener.local_addr()?,
        path
    );
    axum::serve(listener, app(db.clone(), gate))
        .with_graceful_shutdown(async move {
            let name = tokio::select! {
                _ = term.recv() => "SIGTERM",
                _ = int.recv() => "SIGINT",
            };
            tracing::info!("signal {name}");
        })
        .await?;
    db.close().await;
    Ok(())
}
