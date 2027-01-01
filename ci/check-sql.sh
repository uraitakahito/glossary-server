#!/usr/bin/env bash
# Rust の source と移行の SQL に、行を書き替える・消す SQL と、守りの trigger を外す・表を消す SQL が無いかを見る（用語集・用語のバージョン・提案・決めの表は足すだけ。DB の trigger も断る。
# 書き替えてよい表 meta にも、今は足すだけで書く）。
# 見る形（大文字と小文字は問わない・改行をまたいでも見る）:
#   update [or <語>] <表> set ・ delete from ・ insert or replace ・ replace into ・ do update ・ drop trigger ・ drop table
#   （表を消して作り直すと、trigger は発火せずに行が消える。列を足す alter table は、移行で使うので当てない）
# 1 つでも当たれば、file と行を出して exit 1。
# 使い方: ci/check-sql.sh [path…]（既定は crates/server/src と crates/server/migrations。見るのは *.rs と *.sql）
set -euo pipefail

if [ "$#" -eq 0 ]; then
  here=$(cd "$(dirname "$0")" && pwd)
  root=$(dirname "$here")
  set -- "$root/crates/server/src" "$root/crates/server/migrations"
fi

files=$(find "$@" -type f \( -name '*.rs' -o -name '*.sql' \) | LC_ALL=C sort)
if [ -z "$files" ]; then
  echo "NG: 見る file（*.rs・*.sql）が無い: $*" >&2
  exit 1
fi

# perl で file を丸ごと読み、改行をまたいで探す（macOS と Linux のどちらでも同じに動く）。
# shellcheck disable=SC2086
if perl -0777 -ne '
  while (/\b(update(?:\s+or\s+\w+)?\s+[\w."`]+\s+set|delete\s+from|insert\s+or\s+replace|replace\s+into|do\s+update|drop\s+trigger|drop\s+table)\b/gi) {
    my $line = 1 + (substr($_, 0, $-[0]) =~ tr/\n//);
    (my $hit = $1) =~ s/\s+/ /g;
    print "$ARGV:$line: $hit\n";
    $found = 1;
  }
  END { exit($found ? 0 : 1) }
' $files >&2; then
  echo "NG: 行を書き替える・消す SQL か、守りの trigger を外す・表を消す SQL がある（正本の表は足すだけ。crates/server/migrations/0001_init.sql）" >&2
  exit 1
fi
echo "書き替える・消す SQL は無い: $*"
