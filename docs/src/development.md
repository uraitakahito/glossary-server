# 開発

## 道具

- Rust は `rust-toolchain.toml` の版（rustup が入れる）。
- 本は mdBook（`mdbook build docs`）。

## 確かめ

| 確かめ | 命令 | どこで流すか |
|---|---|---|
| 書き方 | `cargo fmt --all --check` | push の前（roster push）と CI |
| lint | `cargo clippy --locked --all-targets -- -D warnings` | push の前と CI |
| 試験 | `cargo test --locked` | push の前と CI |
| 本 | `mdbook build docs` | push の前と CI |
| 弱点と license | `cargo deny --workspace check advisories licenses` | CI（PR ごとと週に 1 度） |

push の前に流す物は `.claude/roles/config.jsonc` の `push` の欄に書く。

## 試験と例のデータ

この repo は公開なので、試験・例・docs のデータ（用語集と用語の名・表示名・説明・人の名）には、作り物と分かる物だけを使う（用語集 `example`・用語 `example.sample-term`・人 `user:idp/00000000-0000-4000-8000-000000000001`）。本物の用語集の中身を書かない。

## crate

| crate | 中身 |
|---|---|
| `crates/core`（`glossary_core`） | 用語集と用語の名・FQN（`example.sample-term`）の読みと、版（`0.3`）の数え方。DB も網も持たない |

server と Smithy から作る骨は、後の段で足す。

## 作る段

| 段 | 中身 |
|---|---|
| 1 | 骨（workspace・CI・本・roster の設定） |
| 2 | Smithy の定義と server の骨 |
| 3 | container の image と release の道 |
| 4 | 読む API と保存 |
| 5 | 身元（IdP の token）と権限（authzdesk） |
| 6 | 提案と承認 |
| 7 | CLI |
| 8 | MCP の口 |
| 9 | 初めの版（0.1.0） |
