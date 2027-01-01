# CLI（`glossary`）

人が terminal から、承認待ちの提案を見て、承認・却下するための命令。server の API を呼ぶ（server を通らずに DB を触る道は無い）。

提案を出す命令は持たない（提案は API か MCP の口から出す）。

## 入れる

repo を取って build する（Rust の toolchain が要る。版は `rust-toolchain.toml`）。

```sh
cargo install --locked --path crates/cli   # ~/.cargo/bin/glossary
```

## 設定

| 環境変数 | 旗 | 中身 | 既定 |
|---|---|---|---|
| `GLOSSARY_SERVER_URL` | `--url` | server の URL | `http://127.0.0.1:8815` |
| `GLOSSARY_IDP_ISSUER` | `login --issuer` | IdP の issuer（server の `GLOSSARY_SERVER_OIDC_ISSUER` と同じ字） | 無い（`login` に要る） |
| `GLOSSARY_IDP_CLIENT_ID` | `login --client-id` | CLI の app client の id（server の `GLOSSARY_SERVER_OIDC_CLIENT_IDS` に在る物） | 無い（`login` に要る） |
| `GLOSSARY_LOGIN_PORT` | `login --port` | サインインの戻りを待つ `127.0.0.1` の口 | `8827` |
| `GLOSSARY_TOKEN_FILE` | | サインインの控えの file | `$XDG_CONFIG_HOME/glossary-server/token.json`（無ければ `~/.config/glossary-server/token.json`） |
| `GLOSSARY_TOKEN` | | access token。在れば、控えの代わりに使う（script のため） | 無い |

## 命令

| 命令 | すること | token |
|---|---|---|
| `glossary login` | browser で IdP にサインインし、access token を控える | |
| `glossary logout` | 控えを消す | |
| `glossary whoami [--json]` | サインインした利用者と、用語集ごとにできる事（提案・承認） | 要る |
| `glossary proposals [--glossary <名>] [--term <名>] [--status pending\|approved\|rejected\|withdrawn\|all] [--json]` | 提案を並べる（既定は承認待ち。新しい順） | 要らない |
| `glossary show <id> [--json]` | 提案 1 つを、今の正本の文と並べて出す。もとにした版が今の版と違えば知らせる | 要らない |
| `glossary approve <id> [--comment <字>]` | 承認する（読む口の文が替わる） | 要る |
| `glossary reject <id> [--comment <字>]` | 却下する（読む口の文は替わらない） | 要る |

承認の流れ:

```sh
glossary login
glossary proposals                     # 承認待ちを見る
glossary show <id>                     # 今の文と提案の文を比べる
glossary approve <id> --comment "よい"  # か、glossary reject <id> --comment "<訳>"
```

断られた時は、server の訳をそのまま出す（権限が無い・自分の出した提案・もとにした版が替わった、など。[提案と承認](proposals.md)）。401 なら `glossary login` でサインインし直す。503（権限を判定できない・混んでいる）なら、少し待って同じ命令を打ち直す（同じ決めの送り直しは、2 重に書かれない）。

## サインイン

`glossary login` は、OIDC の認可 code + PKCE（`S256`・scope `openid`）でサインインする。CLI は password に触れない。

1. IdP の discovery（`<issuer>/.well-known/openid-configuration`）から、認可の道と token の道を引く。
2. `127.0.0.1:8827` で、戻り（`/callback`）を待つ。`127.0.0.1` だけで待ち、戻りを 1 度受けたらすぐ閉じる（待つのは 5 分まで）。
3. browser で IdP のサインインの画面を開く（開かなければ、出た URL を自分で開く。`--no-browser` なら開かない）。
4. 戻りの `state` が送った物と合えば、code を PKCE の verifier と一緒に token の道へ送り、access token を受け取る。
5. access token と期限を、控えの file に書く（folder は 700、file は 600。持ち主だけが読める）。

- **口が塞がっていたら、ほかの口へ逃げずに止まる。**戻り先の URL は IdP の app client に字で登録してあるので、口が違うと IdP が断る。口を替える時は、app client の戻り先も同じ字に替える。
- access token が切れたら（長さは IdP が決める）、もう 1 度 `glossary login` を打つ。取り直しの token（refresh token）は控えない（長く効く秘密を file に置かない）。
- 控えは秘密。ほかの人や AI の session に読ませない。要らなくなったら `glossary logout`。
- IdP との間は TLS を使わない `http://` だけ（手元の代役の IdP が `http://127.0.0.1` のため。server の token の確かめと同じ）。本物の IdP（`https://`）に替える時は、CLI と server の HTTP の client に TLS を足す。

### IdP の app client

CLI のために、app client を 1 つ作る（server の受ける app client の一覧に、その id を足す。[身元と権限](access.md)）。

| 欄 | 値 |
|---|---|
| 種類 | public（client secret 無し） |
| 流れ | 認可 code（`AllowedOAuthFlows: ["code"]`・`AllowedOAuthFlowsUserPoolClient: true`） |
| scope | `openid` |
| 戻り先（`CallbackURLs`） | `http://127.0.0.1:8827/callback` |
