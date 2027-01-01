# 変えたこと

## 未公開

- 骨を置いた: workspace・純粋な計算の crate（`glossary_core`。今は用語集と用語の名・FQN・版の読みだけ）・CI・docs の本・roster の設定。
- API の定義（Smithy。今は `GetHealth` だけ）と、そこから作る server の骨・OpenAPI を置き、server（守りの層・SQLite と 600 の file）を置いた。
- image（Containerfile）と、その確かめ（中身の一覧・設定・秘密の走査・動くか）・release の workflow・本の公開・動かす手順を置いた。
