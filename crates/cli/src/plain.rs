//! server から来た字（提案の表示名・説明・訳・名乗り・添え書き・利用者の名など）を、terminal に出せる字にする。
//!
//! 提案の字は、提案した者が決める。制御字（ANSI の並び・行の頭へ戻る `\r`）や、字の向きを替える字・見えない字を
//! そのまま terminal に出すと、承認者の見る字と、承認で正本に入る字を違えられる。出す前に、見える形（`\u{1b}`）に替える。
//!
//! どの字を替えるかは、server が受ける時に断る字と同じ（`glossary_core::text`）。server が断っても、ここでも替える
//! （前から在る字・ほかの道から入った字のため）。
use std::fmt::Write as _;

use glossary_core::text::unprintable as risky;

/// 1 行の字にする（行分けも含めて、出さない字を `\u{…}` に替える）。
pub fn line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if risky(c) {
            let _ = write!(out, "\\u{{{:x}}}", u32::from(c));
        } else {
            out.push(c);
        }
    }
    out
}

/// いく行かの字を、行ごとに [`line`] にする（行分けは `\n` だけ）。
///
/// 終わりの行分けも 1 行に数える（`"a\n"` は `["a", ""]`）。除くと、終わりの行分けだけが違う 2 つの字が、
/// 同じ字に見える。
pub fn lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    text.split('\n').map(line).collect()
}

/// JSON の字の中の、出さない字を JSON の `\uXXXX` に替える（JSON としての中身は変わらない）。
/// C0 は serde_json がもう替えているので、残り（DEL・C1・字の向き・tag の字など）を替える。
pub fn json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c != '\n' && risky(c) {
            // JSON の escape は 16 bit ごと（BMP の外の字は、サロゲートの対で書く）。
            for unit in c.encode_utf16(&mut [0; 2]) {
                let _ = write!(out, "\\u{unit:04x}");
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 制御字と_向きを替える字を_見える形に替える() {
        assert_eq!(line("見本の用語 sample"), "見本の用語 sample");
        // 行の頭へ戻る・画面を消す・字を隠す。
        assert_eq!(line("good\rbad"), "good\\u{d}bad");
        assert_eq!(line("\u{1b}[2J\u{1b}[8m"), "\\u{1b}[2J\\u{1b}[8m");
        assert_eq!(line("a\nb\tc\u{7f}"), "a\\u{a}b\\u{9}c\\u{7f}");
        // C1（8 bit の CSI）・字の向き・行分け・見えない字。
        assert_eq!(line("\u{9b}31m"), "\\u{9b}31m");
        assert_eq!(line("abc\u{202e}cba"), "abc\\u{202e}cba");
        assert_eq!(line("a\u{2028}b\u{200b}c"), "a\\u{2028}b\\u{200b}c");
        for c in [
            '\u{0}', '\u{1b}', '\u{7f}', '\u{85}', '\u{2066}', '\u{feff}',
        ] {
            assert!(!line(&c.to_string()).contains(c), "{c:?}");
        }
    }

    #[test]
    fn いく行かの字は_行分けだけを残す() {
        assert_eq!(lines(""), Vec::<String>::new());
        assert_eq!(lines("a\nb"), ["a", "b"]);
        assert_eq!(lines("a\nb\n"), ["a", "b", ""]);
        assert_eq!(lines("a\r\nb\n\nc"), ["a\\u{d}", "b", "", "c"]);
    }

    #[test]
    fn json_の字は_中身を変えずに替える() {
        let raw = serde_json::json!({"description": "a\u{1b}[8m\u{9b}b\u{202e}c\u{7f}\u{e0041}\u{e007f}"});
        let text = json(&serde_json::to_string_pretty(&raw).unwrap());
        assert!(text.is_ascii(), "{text}");
        assert!(
            !text.contains('\u{1b}') && !text.contains('\u{7f}'),
            "{text}"
        );
        let back: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(back, raw);
    }
}
