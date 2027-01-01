# 変えたこと

## 未公開

## 0.1.0

初めのバージョン。用語集の正本（SQLite）・読む口・提案と承認の書く口・CLI・MCP の口を持つ。

- 骨を置いた: workspace・純粋な計算の crate（`glossary_core`。今は用語集と用語の名・FQN・版の読みだけ）・CI・docs の本・roster の設定。
- API の定義（Smithy。今は `GetHealth` だけ）と、そこから作る server の骨・OpenAPI を置き、server（守りの層・SQLite と 600 の file）を置いた。
- image（Containerfile）と、その確かめ（中身の一覧・設定・秘密の走査・動くか）・release の workflow・本の公開・動かす手順を置いた。
- 保存（用語集・用語の版・提案・決めの足すだけの表）と、読む操作（用語集と用語の一覧・1 つ・版の履歴・探す）・用語集の取り込み（binary の副命令 `import`）・控え（`GET /api/backup`）を足した。
- 書く口の門を足した: IdP の access token の確かめ・authzdesk への権限の問い（判定できなければ 503）・token の主体とできる事を返す `GetCaller`（`GET /api/caller`）。authzdesk の定義から、訊く側の crate を作る。
- 書く操作を足した: 提案を出す・取り下げる・承認する・却下する（`/api/proposals`）と、用語集を作る（`PUT /api/glossaries/{glossary}`）。承認まで読む口の文は替わらない。自分の出した提案は承認できない。もとにした版が替わった提案は承認できない（409）。同じ id の送り直しは 2 重に書かれない。
- CLI（binary `glossary`）を足した: `login`（browser で IdP にサインイン。認可 code + PKCE。控えの file は 600）・`logout`・`whoami`・`proposals`・`show`・`approve`・`reject`。定義から、API を呼ぶ側の crate を作る。
- 本に「API」の頁を足した（OpenAPI を Redoc で描く。Redoc は repo に置いた 2.5.4 で、外から取らない）。
- MCP の口（`/mcp`。Streamable HTTP）を足した: 道具 `get_term`・`search_terms`・`list_proposals`（読む）と `propose_term`（提案を出す。token が要る）。承認の道具は置かない。
- 提案・決めの添え書き・用語集を作る時の、人の書く欄（表示名・説明・別名・訳・名乗り・添え書き）に、制御字・字の向きを替える字・見えない字を受けない（400。説明だけは行分けと tab を書ける。字は Unicode の一般の区分で決める）。用語集の取り込みも同じ決まりを通す。
- 取り下げられるのは、出した主体（発行元と `sub` が同じ）だけにした（利用者の名が同じだけの別の主体には許さない）。`username` の無い token は 401 で断る。
