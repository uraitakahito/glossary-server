# 提案と承認

正本（読む口が返す文）を替えるのは、**承認された提案だけ**。直したい者は提案を出し、承認の権限を持つ別の者が承認して初めて、用語の版が上がり、読む口の文が替わる。提案だけでは、何も替わらない。

```text
提案を出す（PutProposal）──▶ 承認待ち（pending）──▶ 承認（approved）: 版が 0.1 上がり、読む口の文が替わる
                                    ├──▶ 却下（rejected）: 何も替わらない
                                    └──▶ 取り下げ（withdrawn）: 出した者が引っ込める
```

- 決めは、提案 1 つに 1 つだけ。決めの付いた提案は、もう動かない（直すなら、新しい提案を出す）。
- 提案と決めは、消せない表に残る（誰が・いつ・何を出し、誰が・いつ決めたか）。
- 用語集を作る事だけは、提案を通らない（下の「用語集を作る」）。用語集を消す操作は無い。

## 操作

読む 2 つは token が要らない。書く 4 つは `Authorization: Bearer <access token>` が要る（[身元と権限](access.md)）。

| 操作 | 道 | 要る権限 |
|---|---|---|
| `ListProposals` | `GET /api/proposals` | 無い |
| `GetProposal` | `GET /api/proposals/{id}` | 無い |
| `PutProposal` | `PUT /api/proposals/{id}` | その用語集の `can_edit` |
| `WithdrawProposal` | `POST /api/proposals/{id}/withdraw` | その用語集の `can_edit` で、出した者 |
| `ApproveProposal` | `POST /api/proposals/{id}/approve` | 承認の関係（初めは `can_manage`）で、出した者でない |
| `RejectProposal` | `POST /api/proposals/{id}/reject` | 承認の関係 |

- 一覧は新しい順。`glossary=`・`term=`（`glossary` と一緒に）・`status=`（`pending`・`approved`・`rejected`・`withdrawn`）で絞れる。
- 決めの 3 つは、本文に添え書き `{"comment": "…"}` を書ける（無くてもよい）。

## 提案の種類と、書く欄

| `kind` | する事 | 要る欄 | 承認でできる版 |
|---|---|---|---|
| `term_create` | 用語を作る | `term`・`displayName`・`description`（`synonyms` は書かなければ空） | `0.1` |
| `term_update` | 用語の表示名・説明・別名を直す | `term`・`baseVersion`・`displayName`・`description`・`synonyms` | 今の版 + 0.1 |
| `term_delete` | 用語を消す | `term`・`baseVersion` | 今の版 + 0.1（消した印の付いた版） |
| `term_restore` | 消した用語を戻す | `term`・`baseVersion` | 今の版 + 0.1（消す前の文で戻る） |
| `glossary_update` | 用語集の表示名と説明を直す | `baseRevision`・`displayName`・`description` | 用語集の版の番号 + 1 |

- どの種類にも `glossary`（用語集の名）と `reason`（訳）が要る。`note`（名乗りの添え書き）は書いても書かなくてもよい。
- 表に無い欄を書くと 400（消す提案に `description` を書く、など）。
- `term_update` は、3 つの欄（表示名・説明・別名）を全て書く。書いた物で全て置き換える。
- `baseVersion`・`baseRevision` は、**もとにした版**（出す時の今の版）。下の「もとにした版」。
- 消した用語は、読む口（`GetTerm`・一覧・探す）から消えるが、版の履歴には残る。消した用語と同じ名の用語は、`term_create` でなく `term_restore` で戻す。

```sh
curl -s -X PUT http://127.0.0.1:8815/api/proposals/3f6c1a52-0d0e-4a7b-9a53-1f6f0c3b2a10 \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"glossary":"example","kind":"term_update","term":"sample-term","baseVersion":"0.3",
       "displayName":"見本の用語","description":"直した説明。","synonyms":["見本"],"reason":"説明を直す"}'
```

```sh
curl -s -X POST http://127.0.0.1:8815/api/proposals/3f6c1a52-0d0e-4a7b-9a53-1f6f0c3b2a10/approve \
  -H "Authorization: Bearer $APPROVER_TOKEN" -H 'Content-Type: application/json' -d '{}'
```

## 決まり

### 自分の出した提案は承認できない

提案を出した者は、承認の権限を持っていても、その提案を承認できない（403）。承認の権限を持つ者（組の管理者）は編集の権限も持つので、この決まりは server が守る。

- 同じ者かは、**同じ発行元の同じ `sub`** か、**同じ利用者の名**（大文字と小文字は分けない）で見る。名でも見るのは、IdP を作り直すと `sub` と発行元が替わるため（`sub` だけで見ると、作り直しの後に、自分の前の提案を承認できてしまう）。
- 承認もできる者が提案を出すと、答えの `notice` に知らせが付く。承認できる者が 1 人しか居ない間は、その者の提案は誰も承認できない（ほかの者に提案を頼むか、承認できる者を足す）。
- 却下は、出した者でもできる（取り下げと同じ結果）。
- 取り下げられるのは、出した主体（発行元と `sub` が同じ）だけ。自分の提案を承認できない決まりは利用者の名でも照らすが、取り下げは名では許さない（同じ名の別の人に許さないため）。IdP を作り直した後に、前の提案を引っ込めたい時は、承認者が却下する。

### もとにした版

提案は、出す時の今の版（用語は `baseVersion`、用語集は `baseRevision`）を持つ。承認の時に、今の版がそれと違えば、承認できない（409）。同じ用語に 2 つの提案が出ていて、片方が先に承認された時などに起きる。

- 承認できなかった提案は、承認待ちのまま残る。却下するか、出した者が取り下げて、今の版をもとに出し直す。
- 出す時にも同じ決まりで見る（古い版をもとにした提案・もう在る用語を作る提案・無い用語を直す提案・今の文と同じ提案は、409 で出せない）。

### 同じ要求の送り直し

id は呼ぶ側が決める（UUID など。英数字・`_`・`-` の 8〜64 字）。答えを受け取れなかった時（時間切れ・503）は、**同じ id の同じ要求をそのまま送り直す**。2 重には書かれない。

| 送り直す物 | 答え |
|---|---|
| 同じ id・同じ中身・同じ主体の `PutProposal` | 初めの提案（決めが付いていれば、決めつき） |
| 同じ id の、別の中身か別の主体の `PutProposal` | 409 |
| 同じ主体（発行元と `sub` が同じ）の同じ決め（承認・却下・取り下げ） | 初めの結果 |
| 決めの付いた提案への、別の決め・別の主体の決め | 409 |

### 権限が判定できない時

authzdesk が答えない・IdP に届かない時は、503 で断り、何も書かない（[身元と権限](access.md)）。戻れば、同じ要求がそのまま通る。

### 共用の利用者で出す提案

AI のメンバーの提案は、共用の利用者（IdP の利用者 1 つ）の token で出す。どのメンバーが出したかは、`note` に名乗りを書く（server は確かめない。記録に残すだけ）。共用の利用者の内では、別のメンバーの提案も取り下げられる（主体が同じため）。守るのは承認の側（人の主体と、自分の提案を承認できない決まり）。

## 用語集を作る

| 操作 | 道 | 要る権限 |
|---|---|---|
| `CreateGlossary` | `PUT /api/glossaries/{glossary}`（本文は `displayName`・`description`） | その用語集の区分の `can_manage`（組の管理者） |

1. 先に、authzdesk に区分 `glossary/default/<用語集の名>` を登録する（登録の無い名は、誰にも作れない）。
2. 組の管理者の token で `CreateGlossary` を送る。

- 同じ名・同じ表示名と説明で、同じ主体が送り直せば、初めの用語集を返す。同じ名の用語集がもう在れば 409。
- 作った後の表示名と説明は、提案（`glossary_update`）で直す。名は替えられない。
