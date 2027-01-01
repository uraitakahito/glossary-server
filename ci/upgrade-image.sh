#!/usr/bin/env bash
# 出したバージョンの image が書いた volume を、新しい image が開けるかを見る（バージョンを上げる時と同じ順: 前のバージョンで起こして用語集を取り込み、
# 止めて消し、同じ volume に新しい image を付けて起こす）。新しい image が起き、取り込んだ用語を同じバージョンの番号で返せばよい。
# 移行の SQL の当て直し・DB の形の食い違いで、出したバージョンの data を開けなくなる変更を、出す前に見つける。
# 取り込む用語は作り物だけ（試験の材料と同じ file）。
# 使い方: ci/upgrade-image.sh <新しい image> <前のバージョンの image>
# container の名は upgrade-glossary-server にする（.claude/roles/config.jsonc の環境 glossary-server の match に当てないため）。
# 手元で流す時は、名と port を UPGRADE_NAME・UPGRADE_PORT で、container の命令を UPGRADE_RUNTIME で替えられる
# （既定は upgrade-glossary-server・18881・docker）。
set -euo pipefail

usage='使い方: ci/upgrade-image.sh <新しい image> <前のバージョンの image>'
if [ $# -ne 2 ]; then
  echo "$usage" >&2
  exit 2
fi
new=$1
old=$2
name=${UPGRADE_NAME:-upgrade-glossary-server}
port=${UPGRADE_PORT:-18881}
runtime=${UPGRADE_RUNTIME:-docker}
url=http://127.0.0.1:$port
tmp=${RUNNER_TEMP:-/tmp}
here=$(cd "$(dirname "$0")" && pwd)
# 取り込む材料（作り物の用語集 example）。
terms=$here/../crates/server/tests/data/example.json

up() {
  for _ in $(seq 1 40); do
    if curl -fsS "$url/healthz"; then return; fi
    sleep 0.5
  done
  return 1
}
# 後片付け: container と volume を消す（落ちた時は、消す前に log を出す）。
cleanup() {
  "$runtime" logs "$name" 2>/dev/null || true
  "$runtime" rm -f "$name" >/dev/null 2>&1 || true
  "$runtime" volume rm "$name-data" >/dev/null 2>&1 || true
}
trap cleanup EXIT

# 前のバージョンで起こし、用語集を取り込む。
"$runtime" run -d --name "$name" -p "127.0.0.1:$port:8080" -v "$name-data:/data" "$old"
up | tee "$tmp/upgrade-old.json"
"$runtime" exec -i "$name" /glossary-server import --glossary example --display-name '見本の用語集' - <"$terms"
curl -fsS "$url/api/glossaries/example/terms" >"$tmp/upgrade-before.json"
# 止めて消し、同じ volume に新しい image を付けて起こす（本の「バージョンを上げる」と同じ順）。
"$runtime" stop "$name"
"$runtime" rm "$name"
"$runtime" run -d --name "$name" -p "127.0.0.1:$port:8080" -v "$name-data:/data" "$new"
up | tee "$tmp/upgrade-new.json"
jq -e '.status == "ok"' "$tmp/upgrade-new.json" >/dev/null
# 前のバージョンが書いた用語を、同じ中身で返す（比べるのは、取り込んだ 7 欄。新しいバージョンが答えに足した欄では落とさない）。
fields='[.terms[] | {fullyQualifiedName, name, displayName, status, version, synonyms, description}]'
curl -fsS "$url/api/glossaries/example/terms" >"$tmp/upgrade-after.json"
jq -e '[.terms[].name] == ["alpha-term", "beta-term", "sample-term"]' "$tmp/upgrade-after.json" >/dev/null
if ! diff <(jq -S "$fields" "$tmp/upgrade-before.json") <(jq -S "$fields" "$tmp/upgrade-after.json"); then
  echo "NG: 前のバージョンが書いた用語が、新しい image で同じに読めない" >&2
  exit 1
fi
echo "前のバージョンの volume を開ける: $(jq -r .version "$tmp/upgrade-old.json") → $(jq -r .version "$tmp/upgrade-new.json")（${old} → ${new}）"
