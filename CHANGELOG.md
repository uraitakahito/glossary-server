# 変えたこと

## 未公開

- 骨を置いた: workspace・純粋な計算の crate（`glossary_core`。今は用語集と用語の名・FQN・版の読みだけ）・CI・docs の本・roster の設定。
- API の定義（Smithy。今は `GetHealth` だけ）と、そこから作る server の骨・OpenAPI を置き、server（守りの層・SQLite と 600 の file）を置いた。
- image（Containerfile）と、その確かめ（中身の一覧・設定・秘密の走査・動くか）・release の workflow・本の公開・動かす手順を置いた。
- 保存（用語集・用語の版・提案・決めの足すだけの表）と、読む操作（用語集と用語の一覧・1 つ・版の履歴・探す）・用語集の取り込み（binary の副命令 `import`）・控え（`GET /api/backup`）を足した。
- 書く口の門を足した: IdP の access token の確かめ・authzdesk への権限の問い（判定できなければ 503）・token の主体とできる事を返す `GetCaller`（`GET /api/caller`）。authzdesk の定義から、訊く側の crate を作る。
