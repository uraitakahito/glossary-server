#!/usr/bin/env bash
# image が、空の image の中で起き、/healthz に答え、外の Host と browser からの書き込みと大きすぎる本文を断り、
# 作り物の用語集を取り込んで読み返し（API と MCP の口）、控え（/api/backup）を取れ、止める合図で自分から終わり、同じ volume で起こし直しても
# 用語が残るかを見る。断る答えは restJson1 の形（X-Amzn-Errortype）。取り込む用語は作り物だけ（試験の材料と同じ file）。
# 使い方: ci/smoke-image.sh <image>
# container の名は smoke-glossary-server にする（.claude/roles/config.jsonc の環境 glossary-server の match（--name glossary-server.box・
# -v glossary-server-data* など）に当てないため）。
# 手元で流す時は、名と port を SMOKE_NAME・SMOKE_PORT で替えられる（既定は smoke-glossary-server と 18880）。
set -euo pipefail

usage='使い方: ci/smoke-image.sh <image>'
image=${1:?$usage}
if [ $# -ne 1 ]; then
  echo "$usage" >&2
  exit 2
fi
name=${SMOKE_NAME:-smoke-glossary-server}
port=${SMOKE_PORT:-18880}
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
  if docker inspect "$name" >/dev/null 2>&1; then docker logs "$name" || true; fi
  docker rm -f "$name" >/dev/null 2>&1 || true
  docker volume rm "$name-data" >/dev/null 2>&1 || true
}
trap cleanup EXIT

docker run -d --name "$name" -p "127.0.0.1:$port:8080" -v "$name-data:/data" "$image"
up | tee "$tmp/healthz.json"
jq -e '.status == "ok" and (.version | length > 0) and (.now | length > 0)' "$tmp/healthz.json" >/dev/null
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }
# Host が 127.0.0.1・localhost でない要求は 403（container の名で来た物も。読む側は Host を付け替える）。
test "$(code -H 'Host: evil.example' "$url/healthz")" = 403
test "$(code -H 'Host: glossary-server.box:8080' "$url/healthz")" = 403
# browser の中のページからの書く要求（Origin の付いた POST）も 403。
test "$(code -X POST -H 'Origin: https://evil.example' "$url/healthz")" = 403
# 断る答えは、生成した層の誤りと同じ restJson1 の形（header に型の名・本文は JSON の message）。
for header in 'Host: evil.example' 'Origin: https://evil.example'; do
  curl -s -D "$tmp/forbidden-head.txt" -o "$tmp/forbidden.json" -X POST -H "$header" "$url/healthz"
  tr -d '\r' <"$tmp/forbidden-head.txt" | grep -qix 'x-amzn-errortype: forbidden'
  jq -e '.message | length > 0' "$tmp/forbidden.json" >/dev/null
done
# 本文は 4 MiB まで（越えれば 413 PayloadTooLarge）。
head -c $((4 * 1024 * 1024 + 1)) /dev/zero >"$tmp/large.bin"
test "$(code -X POST -H 'Content-Type: application/json' --data-binary "@$tmp/large.bin" "$url/healthz")" = 413
rm -f "$tmp/large.bin"
# 作り物の用語集を取り込む（動いたままの container の中で副命令を打ち、file は標準入力で渡す）。読む口から、同じバージョンで読める。
docker exec -i "$name" /glossary-server import --glossary example --display-name '見本の用語集' - <"$terms"
curl -fsS "$url/api/glossaries/example/terms/sample-term" >"$tmp/term.json"
jq -e '.term.fullyQualifiedName == "example.sample-term" and .term.version == "1.2" and .term.status == "Approved"' "$tmp/term.json" >/dev/null
# MCP の口（/mcp）も、同じ用語を返す（session 無し・答えは JSON 1 つ）。
curl -fsS -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_term","arguments":{"terms":["example.sample-term"]}}}' \
  "$url/mcp" >"$tmp/mcp.json"
jq -e '.result.isError == false and .result.structuredContent.terms[0].fullyQualifiedName == "example.sample-term" and .result.structuredContent.terms[0].version == "1.2"' "$tmp/mcp.json" >/dev/null
# 同じ用語集は 2 度取り込めない（取り込みは用語集 1 つに 1 度）。
if docker exec -i "$name" /glossary-server import --glossary example - <"$terms"; then
  echo "NG: 同じ用語集を 2 度取り込めた" >&2
  exit 1
fi
# 控えは SQLite の file（頭が決まった字 `SQLite format 3`）。
curl -fsS -o "$tmp/backup.db" "$url/api/backup"
test "$(head -c 15 "$tmp/backup.db")" = 'SQLite format 3'
rm -f "$tmp/backup.db"
# 止める合図（SIGTERM）で、自分から終わるか（PID 1 は受け口が無いと合図を無視する）。
docker stop "$name"
test "$(docker inspect -f '{{.State.ExitCode}}' "$name")" = 0
# （grep -q に pipe でつながない: grep が先に終わると、書く側が SIGPIPE で落ち、pipefail で全体が落ちる）
logs=$(mktemp)
docker logs "$name" >"$logs" 2>&1
grep -q 'signal SIGTERM' "$logs"
grep -q 'glossary-server stopped' "$logs"
rm -f "$logs"
# 起こし直しても、volume の DB を開ける（当てた移行をもう一度当てようとして落ちない）。
docker start "$name"
up
# 起こし直しても、取り込んだ用語が残っている。
curl -fsS "$url/api/glossaries/example/terms" >"$tmp/terms.json"
jq -e '[.terms[].name] == ["alpha-term", "beta-term", "sample-term"]' "$tmp/terms.json" >/dev/null
echo "image は動く: ${image}"
