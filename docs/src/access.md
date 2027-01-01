# 身元と権限（書く口）

token の要る操作（`GetCaller` と、書く操作 = 提案を出す・取り下げる・承認する・却下する・用語集を作る）は、どれも同じ門を通る:

1. 要求の `Authorization: Bearer <token>` を、IdP（人の身元を出すサービス）の access token として確かめる。
2. その主体（`user:idp/<sub>`）が、その用語集にその事をしてよいかを、操作のたびに [authzdesk](https://uraitakahito.github.io/authzdesk/) に訊く。

読む操作は門を通らない（token も見ない）。IdP と authzdesk が止まっていても、読む口は答え、server も起きる。

## token の確かめ

authzdesk が自分の画面のサインインでする確かめと同じ決まり:

- 署名は RS256 だけ（token の頭の `alg` には従わない）。公開鍵は IdP の JWKS から取る。
- `iss` が設定の issuer と字で同じ。
- 期限（`exp`）の内。`nbf`・`iat` が先の時刻でない。時計のずれは 60 秒まで許す。
- `token_use` が `access`（ID token は受けない）。
- `client_id` が、受ける app client の一覧に在る。
- `sub` が `client_id` と違う（機械の token は受けない）。

合わなければ 401（`Unauthorized`。`message` に訳）。主体の名は `user:idp/<sub>`（authzdesk と同じ字）で、記録には token の `username` と発行元も残す。`username` の無い token は受けない（自分の提案を承認できない決まりが、IdP を作り直しても残る利用者の名に依るため）。

- 公開鍵は server が覚え、知らない `kid` の token が来た時だけ取り直す（60 秒に 1 度まで）。覚えた鍵が在る間は、IdP が止まっていても、出ている token を確かめられる。
- 起こした直後（まだ公開鍵を読んでいない）に IdP に届かなければ、確かめられないので 503（`Unavailable`）。IdP が戻れば、server を起こし直さずに通る。
- IdP へは、discovery（`<backchannel>/.well-known/openid-configuration`）と JWKS の 2 つだけを読みに行く。1 度の要求は 2 秒まで。

## 権限（authzdesk への当て方）

| authzdesk の物 | 当てる物 |
|---|---|
| 使い手 | `glossary` |
| 組 | `glossary/default`（設定 `GLOSSARY_SERVER_AUTHZDESK_TENANT`） |
| 区分 | `glossary/default/<用語集の名>`（用語集 1 つに 1 つ） |

| する事 | 訊く関係 |
|---|---|
| 提案を出す・自分の提案を取り下げる | `can_edit` |
| 提案を承認する・却下する | 設定 `GLOSSARY_SERVER_APPROVE_RELATION`（初めは `can_manage` = 組の管理者） |
| 用語集を作る | `can_manage`（組の管理者） |

権限のほかに server が守る決まり（自分の出した提案は承認できない・取り下げられるのは出した者だけ）は [提案と承認](proposals.md)。

- 判定は覚えず、問われるたびに訊く。1 度の問いは 2 秒まで。送り直さない。
- **判定できない時は、必ず断る**（503 `Unavailable`）。authzdesk に届かない・時間切れ・authzdesk が誤りを返した（503・401・403 など）・答えを読めない、のどれでも同じ。「許さない」とは分ける（許すとも許さないとも言っていない）。戻れば、同じ要求をそのまま送り直せる。
- 区分の登録が無い用語集には、誰も書けない。新しい用語集は、先に authzdesk に区分を登録してから作る（[提案と承認](proposals.md) の「用語集を作る」）。
- authzdesk へは `Host: 127.0.0.1` を付け、`Origin` は付けない（authzdesk の入口の守り。container の中から名で訊く時も通る）。

`GET /api/caller` が、token の主体と、用語集ごとにできる事（`canPropose`・`canApprove`）を返す。CLI と画面が、出す操作を決めるのに使う。

## 設定

| 環境変数 | 中身 | 既定 |
|---|---|---|
| `GLOSSARY_SERVER_OIDC_ISSUER` | IdP の issuer（token の `iss` と字で照らす） | 無い |
| `GLOSSARY_SERVER_OIDC_BACKCHANNEL` | server が IdP に行く頭（`http://` だけ） | issuer と同じ |
| `GLOSSARY_SERVER_OIDC_CLIENT_IDS` | 受ける app client の id（`,` で並べる）。glossary 用に作った app client（CLI・画面）だけを書く | 無い |
| `GLOSSARY_SERVER_AUTHZDESK_URL` | authzdesk の頭（`http://` だけ） | 無い |
| `GLOSSARY_SERVER_AUTHZDESK_KEY_FILE` | authzdesk の使い手の鍵を 1 行で書いた file の path | 無い |
| `GLOSSARY_SERVER_AUTHZDESK_TENANT` | authzdesk の `<使い手>/<組>` | `glossary/default` |
| `GLOSSARY_SERVER_APPROVE_RELATION` | 承認・却下の時に訊く関係。固めた authzdesk の定義に在る名（`can_view`・`can_edit`・`can_manage`）だけを受ける | `can_manage` |

- 既定の無い 4 つは、全て書くか、全て書かない。全て書かなければ、server は読む口だけで起き、token の要る操作を 503 で断る。一部だけ書くと、起きずに止まる（どれが無いかを出す）。
- **app client の一覧には、ほかの製品の app client を書かない。**手元の IdP のプールは、ほかの製品と共に使う。ほかの製品の client を書くと、その製品に渡した人の token が、glossary-server の書く口でもそのまま通る（client の照らしが、token の宛先の照らしを兼ねる）。
- 承認の関係に、定義に無い名を書くと、起きずに止まる。authzdesk に関係が足されたら、先に authzdesk の定義のバージョンを上げ（[開発](development.md) の「定義と生成」）、そのバージョンの server で設定を替える。
- 鍵は環境変数に書かない。file に 1 行で書き、container に読むだけで mount して、その path を渡す。鍵の file を読めない・空・空白の混じった字なら、起きずに止まる。
- server は TLS で繋がない（IdP と authzdesk へは、同じ host の中の `http://` だけ）。issuer が `https://` の IdP に替える時は、TLS を解く口を backchannel に書く（server が TLS で繋ぐ作りは、まだ無い）。
- issuer と app client は設定で渡すので、IdP を本物（Amazon Cognito）に替える時も、server の作りは替えない。

### 手元の値

手元の IdP は、Amazon Cognito を真似る代役（Floci）の共有の container `idp.box`、authzdesk は `authzdesk.box`。

| 設定 | host の上で動かす時 | 同じ network の container で動かす時 |
|---|---|---|
| `GLOSSARY_SERVER_OIDC_ISSUER` | `http://127.0.0.1:8814/<プールの id>` | 同じ（token の `iss` の字なので、替えない） |
| `GLOSSARY_SERVER_OIDC_BACKCHANNEL` | 書かない | `http://idp.box:4566/<プールの id>` |
| `GLOSSARY_SERVER_AUTHZDESK_URL` | `http://127.0.0.1:8805` | `http://authzdesk.box:8080` |

- 使い手 `glossary`・組・区分・管理者・使い手の鍵の登録と、IdP の app client・群・利用者を作る手順は、authzdesk の本の「[使い手を足す](https://uraitakahito.github.io/authzdesk/clients.html)」。app client は、authzdesk が群を引くプールと同じプールに作る。CLI の app client の欄（public・認可 code・戻り先）は [CLI](cli.md) の「IdP の app client」。
- 手元の代役の身元の確かめは、本物の Cognito ほど強くない（IdP に届く process は、だれでも利用者を作り、その token を取れる）。手元では、門は「token を出した者が本人か」までは守らない。

## 止まった時・作り直した時

| 起きた事 | 読む口 | 書く口 |
|---|---|---|
| authzdesk（と、その後ろの OpenFGA・Postgres）が止まった | 答える | 503 で断る。何も書かない。戻れば、そのまま通る |
| IdP が止まった | 答える | 覚えた公開鍵で、出ている token の確かめは続く。起こし直した直後の確かめは 503 |
| IdP のプールが新しく作り直された | 答える | issuer・app client・全ての人の `sub` が替わる。出ていた token は全て 401。下の手順で戻す |

IdP のプールが新しく作り直された時（ふつうは起きない。共有の IdP は、プールと利用者を volume に持つ）:

1. authzdesk の本の「使い手を足す」の「プールを新しく作った時」の手順で、app client・群・利用者・組の管理者・区分の編集を戻す。
2. glossary-server の `GLOSSARY_SERVER_OIDC_ISSUER`（と backchannel）・`GLOSSARY_SERVER_OIDC_CLIENT_IDS` を新しい値に替えて、起こし直す。
3. 人はサインインし直す（新しい token を取る）。

提案と決めの記録には、`sub` と並べて利用者の名と発行元も残すので、作り直しの後も、誰の記録だったかを引ける。
