//! 取り込み: 用語集 1 つを、今の用語とバージョンの番号つきで DB に入れる（binary の副命令 `import` が使う。API には置かない）。
//!
//! 取り込む file は、用語の並びの JSON（glossary の repo の `terms/<用語集>.json` の形）:
//! `[{"fullyQualifiedName","name","displayName","status","version","synonyms","description"}, …]`。
//! - 読む口に出るのは承認された文だけなので、状態が `Approved` でない項が 1 つでも在れば、何も書かずに止まる
//!   （承認前の文を、承認された正本として入れないため）。
//! - 用語集 1 つの取り込みは、全て入るか、何も入らないか（1 つの transaction）。もう在る用語集には取り込まない。
use std::collections::HashSet;

use glossary_core::name::{Fqn, GlossaryName, TermName};
use glossary_core::text;
use glossary_core::version::Version;
use serde::Deserialize;

use crate::db::{Db, now};

/// 取り込みの主体（決めた者の欄に書く）。
const IMPORTER: &str = "system:import";
/// 取り込める状態。
const APPROVED: &str = "Approved";
/// 長さの上限（定義の `DisplayName`・`Description`・`Synonyms`・`Synonym` と同じ）。
const DISPLAY_NAME_MAX: usize = 200;
const DESCRIPTION_MAX: usize = 100_000;
const SYNONYMS_MAX: usize = 50;
const SYNONYM_MAX: usize = 200;

/// 取り込む file の 1 項。知らない欄が在れば読まない（形が替わった file を、黙って半分だけ入れない）。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    fully_qualified_name: String,
    name: String,
    display_name: String,
    status: String,
    version: String,
    synonyms: Vec<String>,
    description: String,
}

/// 確かめ終えた 1 項。
struct Checked {
    name: TermName,
    version: Version,
    display_name: String,
    description: String,
    synonyms: String,
}

/// 取り込めない訳。
#[derive(Debug)]
pub enum ImportError {
    /// 用語集の名・表示名・説明が決まりに合わない。
    Glossary(String),
    /// file を JSON の用語の並びとして読めない。
    Parse(serde_json::Error),
    /// 決まりに合わない項（1 行に 1 つ）。
    Entries(Vec<String>),
    /// 承認されていない項（FQN と状態）。
    NotApproved(Vec<String>),
    /// 用語集が、もう在る。
    Exists(String),
    Db(sqlx::Error),
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportError::Glossary(message) => write!(f, "{message}"),
            ImportError::Parse(e) => write!(f, "file を用語の並びの JSON として読めない: {e}"),
            ImportError::Entries(lines) => {
                write!(f, "決まりに合わない項が在る:\n  {}", lines.join("\n  "))
            }
            ImportError::NotApproved(lines) => write!(
                f,
                "承認されていない項が在るので、取り込まない（承認されたバージョンだけを取り込む）:\n  {}",
                lines.join("\n  ")
            ),
            ImportError::Exists(glossary) => {
                write!(
                    f,
                    "用語集 {glossary} は、もう在る（取り込みは用語集 1 つに 1 度）"
                )
            }
            ImportError::Db(e) => write!(f, "DB に書けない: {e}"),
        }
    }
}

impl std::error::Error for ImportError {}

/// 取り込んだ物。
#[derive(Debug, PartialEq, Eq)]
pub struct Imported {
    pub glossary: String,
    pub terms: usize,
}

/// 字の数（定義の `@length` と同じく、Unicode の code point で数える）が `min..=max` に入るか。
fn length_ok(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.chars().count())
}

/// 1 項を確かめる。合わない所を `problems` に足し、合えば確かめ終えた形を返す。
fn check(glossary: &GlossaryName, entry: Entry, problems: &mut Vec<String>) -> Option<Checked> {
    let at = entry.fully_qualified_name.clone();
    let before = problems.len();
    let name = TermName::parse(&entry.name);
    match (&name, Fqn::parse(&entry.fully_qualified_name)) {
        (Some(name), Some(fqn)) if fqn.glossary() == glossary && fqn.term() == name => {}
        _ => problems.push(format!(
            "{at}: fullyQualifiedName が「{glossary}.<name>」の形でない（name は {}）",
            entry.name
        )),
    }
    let version = Version::parse(&entry.version);
    if version.is_none() {
        problems.push(format!("{at}: version {} を読めない", entry.version));
    }
    if !length_ok(&entry.display_name, 1, DISPLAY_NAME_MAX) {
        problems.push(format!(
            "{at}: displayName が 1〜{DISPLAY_NAME_MAX} 字でない"
        ));
    }
    if !length_ok(&entry.description, 0, DESCRIPTION_MAX) {
        problems.push(format!("{at}: description が {DESCRIPTION_MAX} 字を超える"));
    }
    if entry.synonyms.len() > SYNONYMS_MAX
        || entry.synonyms.iter().any(|s| !length_ok(s, 1, SYNONYM_MAX))
    {
        problems.push(format!(
            "{at}: synonyms が {SYNONYMS_MAX} 個までの、1〜{SYNONYM_MAX} 字の並びでない"
        ));
    }
    // 読む人の見る字を違える字（書く口が断る字）は、取り込みでも受けない。
    let mut printable = |field: &str, bad: Option<char>| {
        if let Some(c) = bad {
            problems.push(format!(
                "{at}: {field} に、書けない字（U+{:04X}）が在る",
                u32::from(c)
            ));
        }
    };
    printable("displayName", text::bad_in_line(&entry.display_name));
    printable("description", text::bad_in_lines(&entry.description));
    printable(
        "synonyms",
        entry.synonyms.iter().find_map(|s| text::bad_in_line(s)),
    );
    if problems.len() > before {
        return None;
    }
    Some(Checked {
        name: name?,
        version: version?,
        display_name: entry.display_name,
        description: entry.description,
        // 字の並びは、必ず JSON にできる。
        synonyms: serde_json::Value::from(entry.synonyms).to_string(),
    })
}

/// 用語集 1 つを取り込む。`json` は用語の並びの JSON。
pub async fn import(
    db: &Db,
    glossary: &str,
    display_name: &str,
    description: &str,
    json: &[u8],
) -> Result<Imported, ImportError> {
    let name = GlossaryName::parse(glossary).ok_or_else(|| {
        ImportError::Glossary(format!(
            "用語集の名 {glossary} が決まりに合わない（英小文字・数字・`-`。頭は英小文字か数字。63 字まで）"
        ))
    })?;
    if !length_ok(display_name, 1, DISPLAY_NAME_MAX) {
        return Err(ImportError::Glossary(format!(
            "用語集の表示名が 1〜{DISPLAY_NAME_MAX} 字でない"
        )));
    }
    if !length_ok(description, 0, DESCRIPTION_MAX) {
        return Err(ImportError::Glossary(format!(
            "用語集の説明が {DESCRIPTION_MAX} 字を超える"
        )));
    }
    for (field, bad) in [
        ("表示名", text::bad_in_line(display_name)),
        ("説明", text::bad_in_lines(description)),
    ] {
        if let Some(c) = bad {
            return Err(ImportError::Glossary(format!(
                "用語集の{field}に、書けない字（U+{:04X}）が在る",
                u32::from(c)
            )));
        }
    }
    let entries: Vec<Entry> = serde_json::from_slice(json).map_err(ImportError::Parse)?;

    // 承認されていない項を先に全て挙げる（1 つ直して打ち直し、次で止まる、を繰り返させない）。
    let not_approved: Vec<String> = entries
        .iter()
        .filter(|entry| entry.status != APPROVED)
        .map(|entry| format!("{}（{}）", entry.fully_qualified_name, entry.status))
        .collect();
    if !not_approved.is_empty() {
        return Err(ImportError::NotApproved(not_approved));
    }

    let mut problems = Vec::new();
    let mut seen = HashSet::new();
    let mut checked = Vec::with_capacity(entries.len());
    for entry in entries {
        if let Some(term) = check(&name, entry, &mut problems) {
            if seen.insert(term.name.as_str().to_owned()) {
                checked.push(term);
            } else {
                problems.push(format!("{name}.{}: 同じ名の項が 2 つ在る", term.name));
            }
        }
    }
    if !problems.is_empty() {
        return Err(ImportError::Entries(problems));
    }

    let at = now();
    let mut tx = db.write().begin().await.map_err(ImportError::Db)?;
    let exists: Option<i64> = sqlx::query_scalar("select 1 from glossaries where name = ?1")
        .bind(name.as_str())
        .fetch_optional(&mut *tx)
        .await
        .map_err(ImportError::Db)?;
    if exists.is_some() {
        return Err(ImportError::Exists(name.to_string()));
    }
    sqlx::query("insert into glossaries (name, created_by, created_at) values (?1, ?2, ?3)")
        .bind(name.as_str())
        .bind(IMPORTER)
        .bind(&at)
        .execute(&mut *tx)
        .await
        .map_err(ImportError::Db)?;
    sqlx::query(
        "insert into glossary_revisions \
         (glossary, revision, display_name, description, source, decided_by, created_at) \
         values (?1, 1, ?2, ?3, 'import', ?4, ?5)",
    )
    .bind(name.as_str())
    .bind(display_name)
    .bind(description)
    .bind(IMPORTER)
    .bind(&at)
    .execute(&mut *tx)
    .await
    .map_err(ImportError::Db)?;
    for term in &checked {
        sqlx::query(
            "insert into term_revisions \
             (glossary, name, version, display_name, description, synonyms, deleted, source, decided_by, created_at) \
             values (?1, ?2, ?3, ?4, ?5, ?6, 0, 'import', ?7, ?8)",
        )
        .bind(name.as_str())
        .bind(term.name.as_str())
        .bind(term.version.tenths())
        .bind(&term.display_name)
        .bind(&term.description)
        .bind(&term.synonyms)
        .bind(IMPORTER)
        .bind(&at)
        .execute(&mut *tx)
        .await
        .map_err(ImportError::Db)?;
    }
    // 取り込みを済ませた印。
    sqlx::query("insert into meta (name, value, updated_at) values (?1, ?2, ?3)")
        .bind(format!("import:{name}"))
        .bind(serde_json::json!({ "terms": checked.len() }).to_string())
        .bind(&at)
        .execute(&mut *tx)
        .await
        .map_err(ImportError::Db)?;
    tx.commit().await.map_err(ImportError::Db)?;
    Ok(Imported {
        glossary: name.to_string(),
        terms: checked.len(),
    })
}
