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
| 骨の試験（定義の例から作った protocol の試験） | `cargo test --locked -p glossary_server_sdk` | CI |
| 定義と生成した物が合うか | `ci/gen.sh --check` | CI |
| 定義が出した版から壊れていないか | `ci/gen.sh --diff` | CI |
| 出した移行を替えていないか | `ci/check-migrations.sh` | push の前と CI |
| image に入ってよい物だけが入り、動くか | `ci/check-image.sh`・`ci/smoke-image.sh`（[release を出す](release.md) の「image に入る物」） | CI（job `image`）と release |
| 本（ERROR・WARN の行が出たら落とす） | `ci/docs-build.sh` | push の前と CI |
| 弱点と license | `cargo deny --workspace check advisories licenses` | CI（PR ごとと週に 1 度） |

push の前に流す物は `.claude/roles/config.jsonc` の `push` の欄に書く。

## 試験と例のデータ

この repo は公開なので、試験・例・docs のデータ（用語集と用語の名・表示名・説明・人の名）には、作り物と分かる物だけを使う（用語集 `example`・用語 `example.sample-term`・人 `user:idp/00000000-0000-4000-8000-000000000001`）。本物の用語集の中身を書かない。

## crate

| crate | 中身 |
|---|---|
| `crates/core`（`glossary_core`） | 用語集と用語の名・FQN（`example.sample-term`）の読みと、版（`0.3`）の数え方。DB も網も持たない |
| `crates/server`（`glossary-server`。binary `glossary-server`） | server。生成した骨に処理を入れ、守りの層（`Host`・`Origin`・本文の上限・時間切れ）を前に掛ける。DB は SQLite（`crates/server/migrations/`）で、file は 600 |
| `crates/glossary-server-sdk`（`glossary_server_sdk`） | Smithy の定義 `model/` から smithy-rs が作った server の骨。手で直さない |

## 定義と生成

API は `model/model/glossary-server.smithy` に Smithy で書く。定義を変えたら `ci/gen.sh` を流し、作り直した骨（`crates/glossary-server-sdk/`）と OpenAPI（`docs/src/api-reference/glossary-server.openapi.json`）を一緒に commit する。CI の `ci/gen.sh --check` が、入れてある物と定義が合うかを見る。

- 生成器（`model/smithy-build.json` の Maven の依存）を変えたら、`ci/gen.sh --lock` で `model/smithy-lock.json` を作り直して一緒に commit する。
- 要る物: curl・unzip・jq・shasum・rustfmt（Smithy の CLI は JRE を同梱しているので、Java は要らない）。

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
