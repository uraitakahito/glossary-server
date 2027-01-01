#!/usr/bin/env bash
# ci/check-sql.sh が、見る形を全て当てるかの試験。ci/testdata/bad-sql.rs の 8 つの SQL を、1 つずつ当てて exit 1 で終わる事を見る
# （1 つの形の正規表現が壊れても、script が別の訳で落ちても、ここで落ちる）。
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
want=8
code=0
out=$("$here/check-sql.sh" "$here/testdata/bad-sql.rs" 2>&1) || code=$?
if [ "$code" -ne 1 ]; then
  echo "$out" >&2
  echo "NG: ci/check-sql.sh が exit 1 で終わらない（${code}）" >&2
  exit 1
fi
hits=$(grep -c '^.*bad-sql\.rs:[0-9][0-9]*: ' <<<"$out" || true)
if [ "$hits" -ne "$want" ]; then
  echo "$out" >&2
  echo "NG: ci/check-sql.sh が当てた数が違う（${hits}。$want のはず）" >&2
  exit 1
fi
echo "ci/check-sql.sh は、見る形 $want つを全て当てる"
