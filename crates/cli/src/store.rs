//! サインインの控え（access token など）の file。持ち主だけが読める形（folder は 700、file は 600）で置く。
//!
//! 置き場は、環境変数 `GLOSSARY_TOKEN_FILE`、無ければ `$XDG_CONFIG_HOME/glossary-server/glossary-cli-token.json`、
//! それも無ければ `~/.config/glossary-server/glossary-cli-token.json`。
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;

/// file の mode（持ち主だけが読み書きできる）。
pub const FILE_MODE: u32 = 0o600;
/// folder の mode。
pub const DIR_MODE: u32 = 0o700;

/// サインインの控え。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// token の発行元（IdP の issuer）。
    pub issuer: String,
    /// サインインに使った app client の id。
    pub client_id: String,
    pub access_token: String,
    /// access token が切れる時刻（1970 年からの秒）。
    pub expires_at: u64,
}

/// 控えの file の置き場。`get` は環境変数を読む（試験は作り物を渡す）。
pub fn path(get: impl Fn(&str) -> Option<String>) -> Result<PathBuf, String> {
    let set = |name: &str| get(name).filter(|value| !value.is_empty());
    if let Some(file) = set("GLOSSARY_TOKEN_FILE") {
        return Ok(PathBuf::from(file));
    }
    let base = match (set("XDG_CONFIG_HOME"), set("HOME")) {
        (Some(config), _) => PathBuf::from(config),
        (None, Some(home)) => PathBuf::from(home).join(".config"),
        (None, None) => {
            return Err(
                "サインインの控えの置き場が決まらない（HOME が無い。GLOSSARY_TOKEN_FILE で渡す）"
                    .to_owned(),
            );
        }
    };
    Ok(base.join("glossary-server").join("glossary-cli-token.json"))
}

/// 控えを読む。file が無ければ `None`。
pub async fn load(path: &Path) -> Result<Option<Session>, String> {
    let bytes = match tokio::fs::read(path).await {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{} を読めない: {e}", path.display())),
    };
    serde_json::from_slice(&bytes).map(Some).map_err(|_| {
        format!(
            "{} を読めない（形が違う。glossary login で作り直す）",
            path.display()
        )
    })
}

/// 控えを書く。folder が無ければ 700 で作り、file は 600 で作ってから名を替える（書きかけを読ませない）。
pub async fn save(path: &Path, session: &Session) -> Result<(), String> {
    let fail = |what: &Path, e: io::Error| format!("{} に書けない: {e}", what.display());
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty())
        && tokio::fs::metadata(dir).await.is_err()
    {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| fail(dir, e))?;
        tokio::fs::set_permissions(dir, std::fs::Permissions::from_mode(DIR_MODE))
            .await
            .map_err(|e| fail(dir, e))?;
    }
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".tmp-{}", std::process::id()));
    let temp = path.with_file_name(name);
    let body = serde_json::to_vec_pretty(session).map_err(|e| e.to_string())?;
    let written = async {
        // 前に残った一時の file は消す（symlink なら、symlink そのものが消える）。新しく作る時は、在る物を開かない
        // （create_new。ほかの者が置いた symlink を辿って、別の file に書かない）。
        match tokio::fs::remove_file(&temp).await {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true).mode(FILE_MODE);
        let mut file = options.open(&temp).await?;
        // umask に依らず 600 にする。
        file.set_permissions(std::fs::Permissions::from_mode(FILE_MODE))
            .await?;
        file.write_all(&body).await?;
        file.flush().await?;
        drop(file);
        tokio::fs::rename(&temp, path).await
    }
    .await;
    if let Err(e) = written {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(fail(path, e));
    }
    Ok(())
}

/// 控えを消す。消したら `true`、初めから無ければ `false`。
pub async fn remove(path: &Path) -> Result<bool, String> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("{} を消せない: {e}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 置き場は_名指し_xdg_home_の順に決まる() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            }
        };
        assert_eq!(
            path(env(&[
                ("GLOSSARY_TOKEN_FILE", "/x/t.json"),
                ("HOME", "/home/a")
            ])),
            Ok(PathBuf::from("/x/t.json"))
        );
        assert_eq!(
            path(env(&[("XDG_CONFIG_HOME", "/cfg"), ("HOME", "/home/a")])),
            Ok(PathBuf::from(
                "/cfg/glossary-server/glossary-cli-token.json"
            ))
        );
        // 空の値は、無いのと同じ。
        assert_eq!(
            path(env(&[("XDG_CONFIG_HOME", ""), ("HOME", "/home/a")])),
            Ok(PathBuf::from(
                "/home/a/.config/glossary-server/glossary-cli-token.json"
            ))
        );
        assert!(path(env(&[])).is_err());
    }
}
