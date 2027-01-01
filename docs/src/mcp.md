# MCP の口（`/mcp`）

AI のメンバー（MCP の client）が、用語を読み、提案を出すための口。server と同じ口の道 `/mcp` に在る（host からは `http://127.0.0.1:8815/mcp`）。

- 運び方は Streamable HTTP。session は持たず、要求ごとに JSON 1 つで答える（`GET`・`DELETE` は 405。SSE の流れは使わない）。
- 道具は、同じ process の中で API（[API の決まり](api.md)）を呼ぶ。引数の確かめ・権限・断りの訳は、API と同じ物。
- **承認・却下・取り下げの道具は置かない。**承認は、人が [CLI](cli.md) でする。

## 道具

| 道具 | すること | token |
|---|---|---|
| `get_term` | 承認された用語を、FQN（`<用語集>.<用語>`）で読む。1 度に 10 件まで。無い用語は `notFound` に返す | 要らない |
| `search_terms` | `q` を書けば、名・表示名・別名・説明から探す（`glossary` で絞れる）。書かなければ、`glossary` の用語を名の順に並べる | 要らない |
| `list_proposals` | 提案を並べる（新しい順）。`glossary`・`term`・`status` で絞れる | 要らない |
| `propose_term` | 用語を作る・直す・消す・戻す提案を出す（[提案と承認](proposals.md)）。承認されるまで、読む口の文は替わらない | 要る |

- 一覧（`search_terms`・`list_proposals`）は、`maxResults` と `nextToken` でページを送る（API と同じ）。
- 結果は、API の答えの JSON（`structuredContent` と、同じ JSON の字）。`get_term` だけは `{"terms": […], "notFound": […]}`。
- 答えの字は、API の答えのまま（替えない）。正本の文は、受ける時（提案・取り込み）に「[書けない字](proposals.md#書けない字)」の決まりを通っているので、制御字・見えない字は入っていない。
- 断られた時は、誤りの印（`isError`）の付いた結果で、API の状態・誤りの型・訳を 1 行で返す（例 `409 Conflict: …`）。

### `propose_term`

| 引数 | 中身 |
|---|---|
| `glossary`・`term` | 用語集の名と、用語の名（FQN の後ろの部分） |
| `kind` | `term_create`（作る）・`term_update`（直す）・`term_delete`（消す）・`term_restore`（消した物を戻す）。用語集の表示名と説明を直す提案は、API から出す |
| `baseVersion` | もとにしたバージョン（`get_term` で読んだ今の `version`）。直す・消す・戻すに要る。作る提案には書かない |
| `displayName`・`description`・`synonyms` | 作る・直すに書く（直す提案では、`synonyms` も必ず書く。変えない欄は、今の値をそのまま書く） |
| `reason` | 提案の訳 |
| `note` | 名乗り（どの session が出したか。server は確かめず、記録に残すだけ） |
| `id` | 提案の id（英数字・`_`・`-` の 8〜64 字）。**呼ぶ側が決めて、必ず書く**（UUID など）。答えを受け取れなかった時は、同じ id・同じ中身で送り直す（2 重に書かれない。server が id を作ると、送り直しで同じ提案が 2 つできるので、作らない） |

token は、MCP の要求の `Authorization: Bearer <IdP の access token>` で渡す（MCP の client の設定の header）。server は、それを API の書く口と同じに確かめる（[身元と権限](access.md)）。token が無い・切れた時は `401 Unauthorized: …`、提案の権限が無い時は `403 Forbidden: …` を、誤りの印の付いた結果で返す。

## 守り

API と同じ守りの層が前に掛かる（[動かす](run.md)）。

- `Host` が `127.0.0.1`・`localhost` の要求だけを受ける（ほかは 403）。同じ network の container からは、`http://glossary-server.box:8080/mcp` に `Host: 127.0.0.1` を付けて送る。
- `Origin` の付いた `POST` は 403（browser の中のページからは呼ばせない）。Claude Code の MCP の client は `Origin` を付けない（確かめた。読む口も書く口も 403 にならない）。ほかの MCP の client は確かめていない。
- 本文は 4 MiB まで。答えは 5 秒まで（過ぎれば 503）。

## client の設定の例

```json
{
  "mcpServers": {
    "glossary": { "type": "http", "url": "http://127.0.0.1:8815/mcp" }
  }
}
```

書く道具（`propose_term`）を使う client は、`headers` に `Authorization` を足す（token を出す手は、使う側で用意する）。
