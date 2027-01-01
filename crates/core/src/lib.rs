//! glossary-server の純粋な計算。DB も網も持たない。
//!
//! 用語集と用語の名・FQN の読み（[`name`]）・版の数え方（[`version`]）・提案の決まり（[`proposal`]:
//! 種類ごとの欄・もとにした版の照らし・自分の提案は承認できない）・人の書く字に書けない字（[`text`]）。

pub mod name;
pub mod proposal;
pub mod text;
pub mod version;
