# 変えたこと

## 0.2.0

書く口を開いて動かすための手直し。DB の形は 0.1.0 と同じ（移行は無い）。0.1.0 の volume を、そのまま開ける。

- **CLI のサインインの控えの既定の名を替えた**: `~/.config/glossary-server/token.json` → `~/.config/glossary-server/glossary-cli-token.json`（`$XDG_CONFIG_HOME` が在ればその下）。ほかの物の名と重ならない名にして、file を名指す守り（roster の guard など）を掛けやすくするため。前の名の控えは読まないので、`glossary login` を打ち直す（前の file は消してよい）。`GLOSSARY_TOKEN_FILE` で名指していれば、変わらない。
- CLI は、`http://[::1]` の server に token を付けない（server の入口の守りは `Host` が `127.0.0.1`・`localhost` の要求だけを通すので、前から届かなかった）。
- image の確かめに、出したバージョンが書いた volume を新しい image が開けるかを足した（`ci/upgrade-image.sh`。CI と release）。
- 本: 「動かす」に書く口を開く起こし方を足した。「提案と承認」の却下の文を直した（却下にも承認の権限が要る）。

## 0.1.0

初めのバージョン。用語集の正本を持ち、読む口・提案と承認の書く口・CLI・MCP の口を出す。

- **正本**: 用語集・用語の版・提案・決めを、SQLite（足すだけの表。file は 600）に持つ。用語の版は、承認のたびに 0.1 ずつ上がる。
- **読む口**（token は要らない）: 用語集と用語の一覧・1 つ・版の履歴・探す・提案の一覧と 1 つ（`/api/…`）と、`/healthz`。読めるのは、承認された文だけ。
- **書く口**（人の token が要る）: 提案を出す・取り下げる・承認する・却下する（`/api/proposals`）と、用語集を作る（`PUT /api/glossaries/{glossary}`）。
  - 承認まで、読む口の文は替わらない。自分の出した提案は承認できない。もとにした版が替わった提案は承認できない（409）。同じ id の送り直しは 2 重に書かれない。
  - 取り下げられるのは、出した主体（発行元と `sub` が同じ）だけ。
- **身元と権限**: IdP（OIDC）の access token を確かめ、操作のたびに authzdesk に権限を訊く（判定できなければ 503）。`username` の無い token は 401。token の主体とできる事は `GET /api/caller` で読める。
- **書けない字**: 人の書く欄（表示名・説明・別名・訳・名乗り・添え書き）に、制御字・字の向きを替える字・見えない字を受けない（400。説明だけは行分けと tab を書ける。字は Unicode の一般の区分で決める）。用語集の取り込みも同じ決まりを通す。
- **取り込みと控え**: 用語集の初めの中身は、binary の副命令 `import` で取り込む（承認された項だけ）。DB の揃った控えは `GET /api/backup`。
- **CLI**（binary `glossary`）: `login`（browser で IdP にサインイン。認可 code + PKCE。控えの file は 600）・`logout`・`whoami`・`proposals`・`show`・`approve`・`reject`。server から来た字は、制御字などを見える形に替えて出す。
- **MCP の口**（`/mcp`。Streamable HTTP）: 道具 `get_term`・`search_terms`・`list_proposals`（読む）と `propose_term`（提案を出す。token が要る）。承認の道具は置かない。
- **守り**: `Host` が `127.0.0.1`・`localhost` の要求だけを受け、browser の中のページからの書く要求（`Origin` 付き）を断る。本文は 4 MiB まで。
- **API の定義**: Smithy で書き、server の骨・呼ぶ側の crate・OpenAPI を定義から作る。本の「API」の頁は、OpenAPI を Redoc（repo に置いた 2.5.4。外から取らない）で描く。
- **image と release**: image（arm64。binary 1 つ・空の `/data`・許しの文）は、release の workflow だけが、中身の一覧・設定・秘密の走査・動くかを確かめてから出す。本は、image を出せた時に公開する。
