# API の決まり

道は `/api/…` と `/healthz`。定義は Smithy（`model/model/glossary-server.smithy`）で、OpenAPI は [`api-reference/glossary-server.openapi.json`](api-reference/glossary-server.openapi.json)。操作ごとの入力・出力・誤りは、OpenAPI を Redoc で描いた [API](api-reference/index.md) のページで読める。読む操作は token 無しで読め、書く操作（提案・承認・用語集を作る）には人の token が要る。

## 読む操作

どれも `GET`。手元（`127.0.0.1`）からなら token 無しで読める。SQLite だけで答え、ほかのサービスに依らない。

| 操作 | 道 | 返す物 |
|---|---|---|
| `GetHealth` | `/healthz` | 動いているか・バージョン・今の時刻 |
| `ListGlossaries` | `/api/glossaries` | 用語集の一覧（名の順） |
| `GetGlossary` | `/api/glossaries/{glossary}` | 用語集 1 つ（名・表示名・説明・バージョンの番号） |
| `ListGlossaryRevisions` | `/api/glossaries/{glossary}/revisions` | 用語集の表示名と説明の履歴（新しい順） |
| `ListTerms` | `/api/glossaries/{glossary}/terms` | 用語集の用語の一覧（名の順） |
| `GetTerm` | `/api/glossaries/{glossary}/terms/{term}` | 用語 1 つ |
| `ListTermRevisions` | `/api/glossaries/{glossary}/terms/{term}/revisions` | 用語のバージョンの履歴（新しい順。消したバージョンも出る） |
| `GetTermRevision` | `/api/glossaries/{glossary}/terms/{term}/revisions/{version}` | 用語のバージョン 1 つ |
| `ListProposals` | `/api/proposals` | 提案の一覧（新しい順。`glossary=`・`term=`・`status=` で絞れる） |
| `GetProposal` | `/api/proposals/{id}` | 提案 1 つ（出した者・中身・状態・決め） |
| `SearchTerms` | `/api/terms?q=…` | `q` の字を名・表示名・別名・説明のどれかに含む用語（FQN の順。`glossary=` で用語集を絞れる） |

```sh
curl -s http://127.0.0.1:8815/api/glossaries/example/terms/sample-term
```

```json
{"term":{"fullyQualifiedName":"example.sample-term","glossary":"example","name":"sample-term","displayName":"見本の用語","description":"作り物の説明。","synonyms":["見本"],"status":"Approved","version":"0.3","updatedAt":"2026-12-26T00:00:00Z"}}
```

- **読む口に出るのは、承認された文だけ。**`status` はいつも `Approved`。承認待ちの文は、提案の側に在る（[提案と承認](proposals.md)）。
- **バージョン**は小数 1 桁の字（`0.3`・`2.0`）で、承認 1 つごとに 0.1 上がる（減らない）。取り込んだ用語は、取り込み元のバージョンの番号を引き継ぐ。
- **消した用語**は、`GetTerm`・`ListTerms`・`SearchTerms` に出ない（`GetTerm` は 404）。バージョンの履歴には、消したバージョン（`deleted: true`）も含めて残る。
- **探す**（`SearchTerms`）は、英字の大文字・小文字を問わない。字の並びをそのまま探す（`%`・`_` などの記号に特別な意味は無い）。

## token の要る操作

`Authorization: Bearer <IdP の access token>` を付ける。確かめ方・権限の訊き方・設定は [身元と権限（書く口）](access.md)。

| 操作 | 道 | 返す物 |
|---|---|---|
| `GetCaller` | `GET /api/caller` | token の主体（`subject` = `user:idp/<sub>`・`username`・`issuer`）と、用語集ごとにできる事（`glossaries` = 名の順に `glossary`・`canPropose`・`canApprove`） |
| `PutProposal` | `PUT /api/proposals/{id}` | 出した提案（承認もできる者には、知らせ `notice`） |
| `WithdrawProposal` | `POST /api/proposals/{id}/withdraw` | 取り下げた提案 |
| `ApproveProposal` | `POST /api/proposals/{id}/approve` | 承認した提案（決めに、できたバージョン） |
| `RejectProposal` | `POST /api/proposals/{id}/reject` | 却下した提案 |
| `CreateGlossary` | `PUT /api/glossaries/{glossary}` | 作った用語集 |

種類ごとの欄・自分の提案を承認できない決まり・もとにしたバージョン・送り直しは [提案と承認](proposals.md)。

## ページ送り

一覧は `maxResults`（1〜100。既定 50）で 1 ページの数を決め、次のページが在る時だけ答えに `nextToken` が付く。次のページは、同じ絞りに `nextToken` を足して読む。読めない `nextToken` は 400。

```sh
curl -s 'http://127.0.0.1:8815/api/glossaries/example/terms?maxResults=2'
curl -s 'http://127.0.0.1:8815/api/glossaries/example/terms?maxResults=2&nextToken=<前の答えの nextToken>'
```

## 誤り

誤りの答えは、header `X-Amzn-Errortype` に型の名、本文は JSON の `{"message":…}`。

| status | 型 | いつ |
|---|---|---|
| 400 | `ValidationException` | 引数が決まりに合わない（名の形・`maxResults` の範囲・読めない `nextToken`・読めないバージョンの字・提案の種類に合わない欄） |
| 401 | `Unauthorized` | token の要る操作に、token が無い・受けられない（`WWW-Authenticate: Bearer` が付く） |
| 403 | `Forbidden` | `Host` が `127.0.0.1`・`localhost` でない。browser の中のページからの書く要求（`Origin` の付いた、`GET`・`HEAD` のほかの要求）。書く操作の権限が無い・自分の提案を承認しようとした・他人の提案を取り下げようとした |
| 404 | `NotFound` | 名指した用語集・用語・バージョン・提案が無い |
| 409 | `Conflict` | 今の状態と合わない（もとにしたバージョンが今のバージョンでない・もう決めが在る・同じ id の別の提案や同じ名の用語集が在る） |
| 413 | `PayloadTooLarge` | 本文が 4 MiB を超える |
| 500 | `InternalError` | server の中の失敗（訳は server の記録にだけ書く） |
| 503 | `Unavailable` | 混んでいる・時間切れ（5 秒）。token の確かめか権限の判定ができない（IdP・authzdesk に届かない。書く口の設定が無い）。少し待って送り直す |

## 定義の外の道

| 道 | 中身 |
|---|---|
| `GET /api/backup` | DB の揃った控えを、1 つの SQLite の file で返す（[動かす](run.md) の「控えを取る」）。browser の中のページからの要求は断る |
| `POST /mcp` | MCP の口（[MCP の口](mcp.md)）。AI のメンバーが用語を読み、提案を出す |

用語をまとめて入れる口は API に無い。今の用語集の中身は、server の binary の副命令で取り込む（[動かす](run.md) の「用語集を取り込む」）。空の用語集は `CreateGlossary` で作れる。
