//! 人の書く字（表示名・説明・別名・訳・名乗り・添え書き）に書けない字。
//!
//! 制御字（ANSI の並び・行の頭へ戻る `\r`）や、字の向きを替える字・見えない字は、読む人の見る字と、保存される字を
//! 違えるのに使える（承認者が見て承認した文だけを正本にする、という守りが崩れる）。server は受ける時に断り、
//! CLI は、出す時にも見える形に替える（前から在る字・ほかの道から入った字のため）。

use unicode_general_category::{GeneralCategory, get_general_category};

/// 画面にそのまま出さない字（制御字・字の向きを替える字・見えない字）。行分け（`\n`）と tab も含む。
///
/// 字を 1 つずつ並べず、Unicode の一般の区分で判じる（並べると漏れる。tag の字 U+E0000〜U+E007F は、ASCII の字を
/// 見えない形で運べる）:
/// - 制御字（Cc）・書式の字（Cf: 字の向き・幅の無い字・ソフトハイフン・tag の字など）・行分けと段落分け（Zl・Zp）
/// - 私用の字（Co）・割り当ての無い符号（Cn）: 何が映るかが、読む側の字形で替わる
/// - 区分は印や字だが、何も映らない埋め字（U+034F・U+115F・U+1160・U+3164・U+FFA0）
///
/// 字形を選ぶ印（U+FE00〜U+FE0F・U+E0100〜U+E01EF）は断らない（日本語の異体字と絵文字が使う）。
pub fn unprintable(c: char) -> bool {
    matches!(
        get_general_category(c),
        GeneralCategory::Control
            | GeneralCategory::Format
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator
            | GeneralCategory::PrivateUse
            | GeneralCategory::Unassigned
            | GeneralCategory::Surrogate
    ) || matches!(
        c,
        '\u{034f}' | '\u{115f}' | '\u{1160}' | '\u{3164}' | '\u{ffa0}'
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
        // 字形を選ぶ印・濁点などの結ぶ印・絵文字・全角の空白は書ける。
        assert_eq!(
            bad_in_line("葛\u{e0100}・❤\u{fe0f}・か\u{3099}・🙂・全角\u{3000}空白"),
            None
        );
        // 1 行の欄には、行分けと tab も書けない。
        assert_eq!(bad_in_line("a\nb"), Some('\n'));
        assert_eq!(bad_in_line("a\tb"), Some('\t'));
        for c in [
            '\r',
            '\u{0}',
            '\u{1b}',
            '\u{7f}',
            '\u{85}',
            '\u{9b}',
            '\u{61c}',
            '\u{200b}',
            '\u{200e}',
            '\u{2028}',
            '\u{2029}',
            '\u{202e}',
            '\u{2060}',
            '\u{2066}',
            '\u{feff}',
            // 並べていた頃に漏れていた物: ソフトハイフン・埋め字・ほかの書式の字・tag の字・私用の字・割り当ての無い符号。
            '\u{ad}',
            '\u{34f}',
            '\u{115f}',
            '\u{1160}',
            '\u{180e}',
            '\u{2065}',
            '\u{206a}',
            '\u{3164}',
            '\u{ffa0}',
            '\u{1bca0}',
            '\u{1d173}',
            '\u{e0001}',
            '\u{e0041}',
            '\u{e007f}',
            '\u{e000}',
            '\u{f0000}',
            '\u{378}',
        ] {
            let text = format!("前{c}後");
            assert_eq!(bad_in_line(&text), Some(c), "{c:?}");
            assert_eq!(bad_in_lines(&text), Some(c), "{c:?}");
        }
    }
}
