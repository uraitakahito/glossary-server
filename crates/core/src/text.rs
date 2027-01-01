//! 人の書く字（表示名・説明・別名・訳・名乗り・添え書き）に書けない字。
//!
//! 制御字（ANSI の並び・行の頭へ戻る `\r`）や、字の向きを替える字・見えない字は、読む人の見る字と、保存される字を
//! 違えるのに使える（承認者が見て承認した文だけを正本にする、という守りが崩れる）。server は受ける時に断り、
//! CLI は、出す時にも見える形に替える（前から在る字・ほかの道から入った字のため）。

/// 画面にそのまま出さない字（制御字・字の向きを替える字・見えない字）。行分け（`\n`）と tab も含む。
pub fn unprintable(c: char) -> bool {
    c.is_control() // C0（\n・\r・\t・ESC を含む）・DEL・C1
        || matches!(
            c,
            '\u{061c}'                  // 字の向き（アラビア文字の印）
            | '\u{200b}'..='\u{200f}'   // 幅の無い字・字の向き
            | '\u{2028}' | '\u{2029}'   // 行分け・段落分け
            | '\u{202a}'..='\u{202e}'   // 字の向きの埋め込み・上書き
            | '\u{2060}'..='\u{2064}'   // 見えない字
            | '\u{2066}'..='\u{2069}'   // 字の向きの切り離し
            | '\u{feff}'                // 幅の無い空白
            | '\u{fff9}'..='\u{fffb}'   // 行間の注の印
        )
}

/// 1 行の欄（表示名・別名・訳・名乗り・添え書き）に書けない初めの字。無ければ `None`。
pub fn bad_in_line(text: &str) -> Option<char> {
    text.chars().find(|c| unprintable(*c))
}

/// いく行かの欄（説明）に書けない初めの字。行分け（`\n`）と tab は書ける。
pub fn bad_in_lines(text: &str) -> Option<char> {
    text.chars()
        .find(|c| unprintable(*c) && !matches!(c, '\n' | '\t'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 制御字と_向きを替える字と_見えない字は書けない() {
        assert_eq!(bad_in_line("見本の用語 sample-term（例）"), None);
        assert_eq!(bad_in_lines("1 行目\n\t2 行目"), None);
        // 1 行の欄には、行分けと tab も書けない。
        assert_eq!(bad_in_line("a\nb"), Some('\n'));
        assert_eq!(bad_in_line("a\tb"), Some('\t'));
        for c in [
            '\r', '\u{0}', '\u{1b}', '\u{7f}', '\u{85}', '\u{9b}', '\u{61c}', '\u{200b}',
            '\u{200e}', '\u{2028}', '\u{2029}', '\u{202e}', '\u{2060}', '\u{2066}', '\u{feff}',
        ] {
            let text = format!("前{c}後");
            assert_eq!(bad_in_line(&text), Some(c), "{c:?}");
            assert_eq!(bad_in_lines(&text), Some(c), "{c:?}");
        }
    }
}
