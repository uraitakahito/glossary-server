# CLI（`glossary`）

人が terminal から、承認待ちの提案を見て、承認・却下するための命令。server の API を呼ぶ（server を通らずに DB を触る道は無い）。

提案を出す命令は持たない（提案は API か MCP の口から出す）。

## 入れる

repo を取って build する（Rust の toolchain が要る。バージョンは `rust-toolchain.toml`）。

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
| `GLOSSARY_TOKEN_FILE` | | サインインの控えの file | `$XDG_CONFIG_HOME/glossary-server/glossary-cli-token.json`（無ければ `~/.config/glossary-server/glossary-cli-token.json`） |
| `GLOSSARY_TOKEN` | | access token。在れば、控えの代わりに使う（script のため） | 無い |

## 命令

| 命令 | すること | token |
|---|---|---|
| `glossary login` | browser で IdP にサインインし、access token を控える | |
| `glossary logout` | 控えを消す | |
| `glossary whoami [--json]` | サインインした利用者と、用語集ごとにできる事（提案・承認） | 要る |
| `glossary proposals [--glossary <名>] [--term <名>] [--status pending\|approved\|rejected\|withdrawn\|all] [--json]` | 提案を並べる（既定は承認待ち。新しい順） | 要らない |
| `glossary show <id> [--json]` | 提案 1 つを、今の正本の文と並べて出す。もとにしたバージョンが今のバージョンと違えば知らせる | 要らない |
| `glossary approve <id> [--comment <字>]` | 承認する（読む口の文が替わる） | 要る |
| `glossary reject <id> [--comment <字>]` | 却下する（読む口の文は替わらない） | 要る |

承認の流れ:

```sh
glossary login
glossary proposals                     # 承認待ちを見る
glossary show <id>                     # 今の文と提案の文を比べる
glossary approve <id> --comment "よい"  # か、glossary reject <id> --comment "<訳>"
```

提案の字（表示名・説明・別名・訳・名乗り・添え書き）と利用者の名は、server から来たまま terminal に出さない: 制御字（ANSI の並び・行の頭へ戻る `\r` など）・字の向きを替える字・見えない字を、見える形（`\u{1b}`）に替えて出す（提案した者が、承認者の見る字と、承認で正本に入る字を違えられないように）。`--json` では、同じ字を JSON の `\uXXXX` にする（JSON としての中身は変わらない）。

断られた時は、server の訳を出す（権限が無い・自分の出した提案・もとにしたバージョンが替わった、など。[提案と承認](proposals.md)）。401 なら `glossary login` でサインインし直す。503（権限を判定できない・混んでいる）なら、少し待って同じ命令を打ち直す（同じ決めの送り直しは、2 重に書かれない）。

## サインイン

`glossary login` は、OIDC の認可 code + PKCE（`S256`・scope `openid`）でサインインする。CLI は password に触れない。

1. IdP の discovery（`<issuer>/.well-known/openid-configuration`）から、認可の道と token の道を引く。
2. `127.0.0.1:8827` で、戻り（`/callback`）を待つ。`127.0.0.1` だけで待ち、送った `state` の付いた戻りを 1 度受けたらすぐ閉じる（待つのは 5 分まで。`state` の合わない要求は、受けずに待ち続ける）。
3. browser で IdP のサインインの画面を開く（開かなければ、出た URL を自分で開く。`--no-browser` なら開かない）。
4. 戻りの code を、PKCE の verifier と一緒に token の道へ送り、access token を受け取る。
5. access token と期限を、控えの file に書く（folder は 700、file は 600。持ち主だけが読める）。

- **口が塞がっていたら、ほかの口へ逃げずに止まる。**戻り先の URL は IdP の app client に字で登録してあるので、口が違うと IdP が断る。口を替える時は、app client の戻り先も同じ字に替える。
- access token が切れたら（長さは IdP が決める）、もう 1 度 `glossary login` を打つ。取り直しの token（refresh token）は控えない（長く効く秘密を file に置かない）。
- 控えは秘密（承認できる人の token そのもの）。要らなくなったら `glossary logout`。file の 600 は、ほかの OS の利用者からは守るが、**同じ OS の利用者で動く process（AI のメンバーの session を含む）からは守らない**。AI のメンバーを同じ利用者で動かす host では、控えの file を、メンバーの命令を止める守り（roster の guard）の的に入れる（OpenMetadata の書く利用者の file と同じ形。切り替えの時に、共有の環境の持ち主に頼む）。
- token は、手元の server（`http://127.0.0.1`・`http://localhost`）にだけ付ける。`--url`・`GLOSSARY_SERVER_URL` が手元でなければ、token の要る命令は送らずに断る（server との間は TLS の無い `http://` なので、手元でない先に付けると token が網に平文で出る）。
- IdP との間は TLS を使わない `http://` だけ（手元の代役の IdP が `http://127.0.0.1` のため。server の token の確かめと同じ）。本物の IdP（`https://`）に替える時は、CLI と server の HTTP の client に TLS を足す。

### IdP の app client

CLI のために、app client を 1 つ作る（server の受ける app client の一覧に、その id を足す。[身元と権限](access.md)）。

| 欄 | 値 |
|---|---|
| 種類 | public（client secret 無し） |
| 流れ | 認可 code（`AllowedOAuthFlows: ["code"]`・`AllowedOAuthFlowsUserPoolClient: true`） |
| scope | `openid` |
| 戻り先（`CallbackURLs`） | `http://127.0.0.1:8827/callback` |
