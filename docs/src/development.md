# 開発

## 道具

- Rust は `rust-toolchain.toml` のバージョン（rustup が入れる）。
- 本は mdBook（`ci/docs-build.sh` で作る。中で `mdbook build docs` を流し、ERROR・WARN の行が出たら落とす）。「API」のページは Redoc で描く（下の「API のページ」）。
- mdBook のバージョンは `.github/workflows/docs.yml` の `MDBOOK_VERSION` と `MDBOOK_SHA256`。上げる時は、作った本の `api-reference/index.html` が Redoc のページのまま残るかを見る（mdBook は `api-reference/index.md` から作るページを、同じ名の `index.html` で上書きさせて置く。0.5.4 では残る。残らなければ `ci/docs-api-check.sh` が落とす）。

## 確かめ

| 確かめ | 命令 | どこで流すか |
|---|---|---|
| 書き方 | `cargo fmt --all --check` | push の前（roster push）と CI |
| lint | `cargo clippy --locked --all-targets -- -D warnings` | push の前と CI |
| 試験 | `cargo test --locked` | push の前と CI |
| 骨の試験（定義の例から作った protocol の試験） | `cargo test --locked -p glossary_server_sdk` | CI |
| 定義と生成した物が合うか | `ci/gen.sh --check` | CI |
| 定義が出したバージョンから壊れていないか | `ci/gen.sh --diff` | CI |
| 正本の表を書き替える・消す SQL と、守りの trigger を外す・表を消す SQL が、source と移行に無いか | `ci/check-sql.sh`（見る形を全て当てるかは `ci/test-check-sql.sh`） | push の前と CI |
| 出した移行を替えていないか | `ci/check-migrations.sh` | push の前と CI |
| image に入ってよい物だけが入り、動くか | `ci/check-image.sh`・`ci/smoke-image.sh`・`ci/upgrade-image.sh`（[release を出す](release.md) の「image に入る物」） | CI（job `image`）と release |
| 本（ERROR・WARN の行が出たら落とす） | `ci/docs-build.sh` | push の前と CI |
| API のページの Redoc | `ci/docs-redoc.sh --check`（`docs/src/api-reference/redoc/` が、固めたバージョンの Redoc と同じか） | push の前と CI |
| API のページに操作がみな出るか | `ci/docs-api-check.sh docs/book`（作った本を 127.0.0.1 で出し、headless の Chrome で開いて、OpenAPI の操作がみな描かれたか）・`ci/test-docs-api-check.sh`（DOM を読む所の試験。Chrome は要らない） | CI（Chrome が要るので、push の前には試験だけ） |
| 弱点と license | `cargo deny --workspace check advisories licenses` | CI（PR ごとと週に 1 度） |

push の前に流す物は `.claude/roles/config.jsonc` の `push` の欄に書く。

## 試験と例のデータ

この repo は公開なので、試験・例・docs のデータ（用語集と用語の名・表示名・説明・人の名）には、作り物と分かる物だけを使う（用語集 `example`・用語 `example.sample-term`・人 `user:idp/00000000-0000-4000-8000-000000000001`）。本物の用語集の中身を書かない。

試験は、本物の IdP と authzdesk に繋がない。偽の IdP（試験の中で RSA の鍵を作って token に署名する。鍵は repo に置かない）と偽の authzdesk を、同じ process の中に立てる（`crates/server/tests/common/`）。CLI の試験（`crates/cli/tests/`）も同じ道具を使い、本物の server を空いた口で起こして、サインインから承認までを通す（偽の IdP が、認可の道と token の道にも答える。共有の口 8827 では待たない）。

## crate

| crate | 中身 |
|---|---|
| `crates/core`（`glossary_core`） | 用語集と用語の名・FQN（`example.sample-term`）の読み、バージョン（`0.3`）の数え方、提案の決まり（種類ごとの欄・もとにしたバージョンの照らし・自分の提案は承認できない）。DB も網も持たない |
| `crates/server`（`glossary-server`。binary `glossary-server`） | server（[MCP の口](mcp.md) `/mcp` も持つ。rmcp の Streamable HTTP の server に、API を中から呼ぶ道具を載せる）。生成した骨に処理を入れ、守りの層（`Host`・`Origin`・本文の上限・時間切れ）を前に掛ける。DB は SQLite（`crates/server/migrations/`）で、file は 600。副命令 `import` で用語集を取り込む |
| `crates/cli`（`glossary-cli`。binary `glossary`） | 人が terminal から使う [CLI](cli.md)。サインイン（認可 code + PKCE）・承認待ちを見る・承認・却下。server の API を、生成した呼ぶ側の crate で呼ぶ |
| `crates/glossary-server-sdk`（`glossary_server_sdk`） | Smithy の定義 `model/` から smithy-rs が作った server の骨。手で直さない |
| `crates/glossary-server-client`（`glossary_server_client`） | 同じ定義から smithy-rs が作った、API を呼ぶ側の crate（CLI が使う）。手で直さない |
| `crates/authzdesk-client`（`authzdesk_client`） | 権限を訊く先 authzdesk の定義（`model/authzdesk/`）から smithy-rs が作った、訊く側の crate。手で直さない |

## 保存

表は `crates/server/migrations/0001_init.sql`。正本は「足すだけ」の表で持つ。

| 表 | 中身 | 書き方 |
|---|---|---|
| `glossaries` | 用語集（名・作った者・作った時） | 足すだけ |
| `glossary_revisions` | 用語集のバージョン（表示名・説明）。いちばん新しいバージョンが今の正本 | 足すだけ |
| `term_revisions` | 用語のバージョン（バージョンの番号・表示名・説明・別名・消した印）。いちばん新しいバージョンが今の正本 | 足すだけ |
| `proposals` | 提案（種類・もとにしたバージョン・提案する中身・訳・出した者） | 足すだけ |
| `decisions` | 決め（承認・却下・取り下げ。提案 1 つに 1 つまで・決めた者・承認でできたバージョン） | 足すだけ |
| `meta` | 取り込みを済ませた印など | 書き替えてよい |

- 足すだけの表は、書き替えと消しを DB の trigger が断る。source と移行の SQL に、書き替えの SQL（`update … set`・`delete from`・`insert or replace`・`replace into`・`do update`）と、守りの trigger を外す・表を消す SQL（`drop trigger`・`drop table`）が無い事は、`ci/check-sql.sh` が見る（見る形を全て当てるかは `ci/test-check-sql.sh`）。
- 承認は、もとにしたバージョンの照らし・バージョンを足す・決めを足すを、1 つの transaction でする（書く接続は 1 本。始めに書く鍵を取る）。権限を authzdesk に訊く間は、書く接続を握らない。提案の決まり（種類ごとの欄・バージョンの照らし・同じ者かの見方）は `glossary_core` の `proposal` に在り、DB に依らない。
- 用語のバージョンは、10 倍の整数で持つ（`0.3` は 3）。字にするのは `glossary_core` の `Version` だけで、いつも小数 1 桁で返す。
- 初めのバージョンを出すまでは、移行 `0001_init.sql` を直してよい（出した後は足すだけ。`ci/check-migrations.sh` が見る）。

## 定義と生成

API は `model/model/glossary-server.smithy` に Smithy で書く。定義を変えたら `ci/gen.sh` を流し、作り直した骨（`crates/glossary-server-sdk/`）と OpenAPI（`docs/src/api-reference/glossary-server.openapi.json`）を一緒に commit する。CI の `ci/gen.sh --check` が、入れてある物と定義が合うかを見る。

- 生成器（`model/smithy-build.json` の Maven の依存）を変えたら、`ci/gen.sh --lock` で `model/smithy-lock.json` を作り直して一緒に commit する。
- authzdesk の定義（`model/authzdesk/authzdesk.smithy`）は、authzdesk の release の tag の file を取った物で、手で直さない。バージョンは `ci/upstream.env`、file の digest は `ci/gen.sh` の `PINS` に固める。**authzdesk のバージョンを上げる時**は、(1) `ci/upstream.env` のバージョンを替える (2) その tag の `model/model/authzdesk.smithy` の sha256 を `PINS` に書く (3) `ci/gen.sh` を流す（tag から取り直し、digest を照らし、`crates/authzdesk-client/` を作り直す）(4) 試験を流す、を 1 つの commit にする。`ci/gen.sh --check` は authzdesk の repo に取りに行かず、入れてある file を digest で見る。
- 要る物: curl・unzip・jq・shasum・rustfmt（Smithy の CLI は JRE を同梱しているので、Java は要らない）。

## API のページ

本の「[API](api-reference/index.md)」のページ（`docs/src/api-reference/`）は、`ci/gen.sh` が定義から作った OpenAPI（`glossary-server.openapi.json`）を、[Redoc](https://github.com/Redocly/redoc) で描く。説明の文はみな定義（`model/model/glossary-server.smithy` の `///` の注と `@tags`、分類の説明は `model/smithy-build.json` の `openapi` の `jsonAdd`）に書き、ページに手書きの文は持たない。定義を替えれば、`ci/gen.sh` でページも替わる。

| file | 中身 |
|---|---|
| `index.html` | Redoc のページ。Content-Security-Policy で、読む人の browser から外へ取りに行くのを止める |
| `init.js`・`style.css` | Redoc を起こす設定と、上の帯 |
| `index.md` | 目次と検索に載せるための置き字。mdBook が作る同じ名のページは、`index.html` が上書きする |
| `redoc/` | Redoc の standalone と許しの文（`ci/docs-redoc.sh` が置く。手で直さない） |

- Redoc を上げる時は、`ci/docs-redoc.sh` の `REDOC_VERSION`・`REDOC_INTEGRITY`（npm の registry の `dist.integrity`）と 3 つの sha256 を一緒に替え、`ci/docs-redoc.sh` を流して commit する。公開から 2 日たっていないバージョンは使わない。3.x は、読む人の browser から Redocly へ使われ方を送るので使わない。
- 手元で `ci/docs-api-check.sh` を流す時は、Chrome を起こす命令を `DOCS_API_CHROME` で渡す（既定は `google-chrome`・`chromium`・`chromium-browser` の初めに見つかった物）。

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
| 9 | 初めのバージョン（0.1.0） |
