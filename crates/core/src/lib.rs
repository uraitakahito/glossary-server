//! glossary-server の純粋な計算。DB も網も持たない。
//!
//! 今あるのは、用語集と用語の名・FQN の読み（[`name`]）と、版の数え方（[`version`]）だけ。
//! 提案の決まり（もとにした版の照らし・自分の提案は承認できない）は、後の段で足す。

pub mod name;
pub mod version;
