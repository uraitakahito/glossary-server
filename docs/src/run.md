# 動かす

glossary-server は、公開済みの image を Docker などの container ランタイムで起動して使う。ランタイムは、OCI の image を動かせる物ならよい（Apple Container・Docker・Podman など。下の「container ランタイム」）。host（glossary-server を動かす環境）の `127.0.0.1` だけに出し、LAN にもインターネットにも開かない。用語の中身は、container の volume の DB にだけ置く。

> [!WARNING]
> glossary-server の container を起こす・止める・バージョンを上げる・消すのと、data の volume（`glossary-server-data-v1`）に触るのは、**決まったメンバーだけ**がする。repo の `.claude/roles/config.jsonc` の環境 `glossary-server` で、`--name glossary-server.box`・`container stop glossary-server.box`・`docker stop glossary-server.box`・`podman stop glossary-server.box`・`-v glossary-server-data…` などに当たる命令は、ほかのメンバーには断られる（Apple Container・Docker・Podman の命令を見る）。ほかの container ランタイムの命令と、`docker run --name=glossary-server.box` のように旗と値を `=` でつないだ命令は、断られないことがあるが、決まりは同じ。
>
> 止めると、用語を読む口（docs への書き出し・MCP）が読めなくなる。volume を消すと、用語と承認の記録が戻らない（戻せるのは写しからだけ）。

| 物 | 値 |
|---|---|
| image | `ghcr.io/uraitakahito/glossary-server:v<version>`（[release](https://github.com/uraitakahito/glossary-server/releases) に digest がある。arm64 だけなので、arm64 の host で動かす） |
| container | `glossary-server.box`（`127.0.0.1:8815` → 中の 8080。メモリは 200 MiB（Apple Container で付けられる下限）、CPU は 1） |
| URL | host からは `http://127.0.0.1:8815/`（道は [API の決まり](api.md)）。同じ network の container（画面 glossary-view）からは `http://glossary-server.box:8080/` に `Host: 127.0.0.1` を付けて |
| DB | 名前つきの volume `glossary-server-data-v1`（中の `/data/glossary-server.db`。file は 600）。host の folder は mount しない |
| 設定 | 環境変数 `GLOSSARY_SERVER_DB`（既定 `/data/glossary-server.db`）・`GLOSSARY_SERVER_LISTEN`（既定 `0.0.0.0:8080`）。image の既定のままでよい。書く口（token の確かめと権限の判定）の設定は [身元と権限（書く口）](access.md) で、起こし方は下の「書く口を開いて起こす」。書かなければ、読む口だけで起きる |
| 鍵の file | 書く口を開く時だけ。authzdesk の使い手の鍵を 1 行で書いた file を、host の `~/.config/glossary-server/server/`（folder は 700・file は 600）に置き、folder を読むだけで container に付ける（中の `/keys`）。repo・CI・共有の folder に置かない |
| 外へのつながり | token の要る操作の時だけ、IdP（公開鍵を取る）と authzdesk（権限を訊く）につなぐ。読む操作は、どこにもつながない。起きる時にも、どこにもつながない |

## container ランタイム

このページの命令は、Apple Container の `container` で書く。Docker と Podman では、頭の `container` を `docker`・`podman` に替えて打つ。替えるだけでは通らないのは、次の 2 つ:

- `container list`: Docker・Podman では、`docker ps`・`podman ps`。
- `container system …`: Apple Container だけの命令。Docker・Podman では打たない（ランタイムは、それぞれの起こし方で起こす。名前で引くための用意は、下の「container の名前と DNS」）。

## container の名前と DNS

名前は `glossary-server.box`。API を読む container と同じ network に置き、名前で引かせる。IP アドレスは起こし直すと替わりうるので、IP アドレスでは書かない。名前で引くための用意は、container ランタイムによって違う:

- **Apple Container**: 名前の `.` の後ろ（`box`）を DNS の domain として、同じ network（`default`）の container に名前で答える。domain `box` は、host に前からある物を使う（`container system dns list` に出る）。無い host では、`sudo container system dns create box` で作る（管理者のパスワードが要る）。
- **Docker・Podman**: 名前で引けるのは、自分で作った network の中だけ（初めからある network では引けない）。`docker network create <network>` で作り、glossary-server と、API を読む container の両方の `run` に `--network <network>` を足す（バージョンを上げる時の `run` にも）。host からだけ読むなら、要らない。

### 同じ network の container からは、Host を付け替えて読む

glossary-server が受けるのは、`Host` が `127.0.0.1`・`localhost` の要求だけ（ほかは 403）。browser で開いたほかのページが glossary-server を読む・書く（DNS rebinding など）のを断るため。だから、中から読む側は、`http://glossary-server.box:8080/` に `Host: 127.0.0.1` を付け替えて送る（名前のままの `Host: glossary-server.box:8080` は 403）。

`Origin` の付いた書く要求（`GET`・`HEAD` のほか）も 403。CLI と script は `Origin` を付けない。host の外（LAN・インターネット）からは、`-p 127.0.0.1:…` で出すので、そもそも届かない。

## 初めて起こす

```sh
container system dns list                    # Apple Container だけ。domain box が出るか（出なければ、上の節）
container image pull ghcr.io/uraitakahito/glossary-server:v0.2.0
container image inspect ghcr.io/uraitakahito/glossary-server:v0.2.0 | grep -o 'sha256:[0-9a-f]*'   # release の digest がこの中にあるか
container volume create glossary-server-data-v1
container run -d --name glossary-server.box -p 127.0.0.1:8815:8080 -v glossary-server-data-v1:/data -m 200M --cpus 1 ghcr.io/uraitakahito/glossary-server:v0.2.0
```

- digest の見方: `container image inspect` の行が出す値のどれかが、release の digest と同じならよい。Apple Container の `container image list` に出る digest は、Apple Container が付ける別の値なので、比べるのに使わない。
- `container volume create` は初めての時だけ。2 度目からは、volume はもうある。
- 起きる時に、まだ当てていない移行の SQL（`crates/server/migrations/`）を DB に当てる。DB の file が無ければ 600 で作り、在れば 600 に直す。

> [!WARNING]
> `-p` には必ず `127.0.0.1:` を書く。`-p 8815:8080` と書くと LAN に開く。

上の行は、読む口だけで起こす（token の要る操作は 503）。提案と承認を使うなら、次の節の行で起こす。

## 書く口を開いて起こす

書く口は、IdP（token の確かめ）と authzdesk（権限の判定）の設定を渡して開く。設定の意味と手元の値は [身元と権限（書く口）](access.md)。先に、IdP の app client と authzdesk の登録（使い手・組・区分・管理者・鍵）を済ませる（同じページの「手元の値」の下）。

```sh
mkdir -p -m 700 ~/.config/glossary-server/server
# authzdesk が出した使い手の鍵を、1 行で ~/.config/glossary-server/server/glossary-authzdesk-key に書く（鍵は 1 度しか出ない）。
# file は umask 077 の下で作り、作る時から本人だけが読める 600 にする（作った後に chmod するのでは、その間ほかの利用者に読める）。
(umask 077 && "${EDITOR:-vi}" ~/.config/glossary-server/server/glossary-authzdesk-key)
container run -d --name glossary-server.box -p 127.0.0.1:8815:8080 -v glossary-server-data-v1:/data \
  -v "$HOME/.config/glossary-server/server:/keys:ro" \
  -e GLOSSARY_SERVER_OIDC_ISSUER=http://127.0.0.1:8814/<プールの id> \
  -e GLOSSARY_SERVER_OIDC_BACKCHANNEL=http://idp.box:4566/<プールの id> \
  -e GLOSSARY_SERVER_OIDC_CLIENT_IDS=<CLI の app client の id>,<書く口の helper の app client の id> \
  -e GLOSSARY_SERVER_AUTHZDESK_URL=http://authzdesk.box:8080 \
  -e GLOSSARY_SERVER_AUTHZDESK_KEY_FILE=/keys/glossary-authzdesk-key \
  -m 200M --cpus 1 ghcr.io/uraitakahito/glossary-server:v0.2.0
```

- 鍵は、命令の引数にも環境変数にも書かない。file に書き、その folder を読むだけ（`:ro`）で付ける。鍵を file に書く時も、鍵の字を命令の引数にしない（editor で書くか、鍵を出す命令の出力をそのまま file に向ける）。
- 付ける folder は、鍵の file だけを置く `~/.config/glossary-server/server/`。1 つ上の `~/.config/glossary-server/` は付けない（CLI のサインインの控えが在る。[CLI](cli.md)）。
- 鍵の file の名は `glossary-authzdesk-key`（ほかの物の名と重ならない名にして、file を名指す守りを掛けやすくする）。
- `GLOSSARY_SERVER_AUTHZDESK_TENANT`（既定 `glossary/default`）と `GLOSSARY_SERVER_APPROVE_RELATION`（既定 `can_manage`）は、既定と違う時だけ `-e` で足す。
- 設定を替える・鍵を替える時は、「控えを取る」の後に `container stop`・`container rm` をし、替えた行で `container run` を打つ（`-e` と `-v` は、起こした後に替えられない。volume はそのまま付く）。
- 4 つの設定（issuer・app client・authzdesk の頭・鍵の file）を一部だけ書く・鍵の file を読めない時は、起きずに止まる（`container logs glossary-server.box` に訳が出る）。

## 止める・起こし直す

```sh
container stop glossary-server.box
container start glossary-server.box
```

止める合図で、受けている要求を終えてから閉じる。

## 確かめる

1. `container list` に `glossary-server.box` が `running` で出る。
2. `curl -s http://127.0.0.1:8815/healthz` が `{"status":"ok","version":"<version>","now":"…"}` を返す（`version` が起こしたバージョン）。
3. `lsof -nP -iTCP:8815 -sTCP:LISTEN` が `127.0.0.1:8815` だけを出す（`*:` で始まる行があれば LAN に開いている）。
4. `curl -s -o /dev/null -w '%{http_code}' -H 'Host: evil.example' http://127.0.0.1:8815/healthz` が `403`。
5. 書く口を開いて起こした時: `curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:8815/api/caller` が `401`（token が無いので断る。`503` なら、書く口の設定が渡っていない）。IdP と authzdesk まで届くかは、サインインして `glossary whoami` で見る（[CLI](cli.md)）。

## バージョンを上げる

1. [CHANGELOG.md](https://github.com/uraitakahito/glossary-server/blob/main/CHANGELOG.md) で、API と移行の SQL が変わるかを見る（移行が足されたバージョンは、当てた後に前のバージョンへ戻せない）。
2. 新しいバージョンの image を pull し、digest を release の値と見比べる（「初めて起こす」の `container image pull` と `container image inspect` の行のバージョンを替えて打つ）。
3. 「控えを取る」をする。
4. 止めて、container を消し、新しいバージョンで起こす。volume はそのまま付くので、data は残る。

   ```sh
   container stop glossary-server.box
   container rm glossary-server.box
   container run -d --name glossary-server.box -p 127.0.0.1:8815:8080 -v glossary-server-data-v1:/data -m 200M --cpus 1 ghcr.io/uraitakahito/glossary-server:v<新しいバージョン>
   ```

   書く口を開いて起こしていた時は、「書く口を開いて起こす」の行（`-v` の鍵の folder と `-e` の設定）の image のバージョンだけを替えて打つ。前の設定は、消す前に `container inspect glossary-server.box` で見られる。

5. 「確かめる」をする。駄目なら、`container stop glossary-server.box`・`container rm glossary-server.box` の後、前のバージョンで `container run` を打つ（書く口を開いて起こしていた時は、ここも「書く口を開いて起こす」の行で。移行が足されていなければ、同じ volume で起きる。足されていたら、3 の控えから戻す。「控えから戻す」）。
6. 古い image は `container image rm` で消す。

## 用語集を取り込む

用語集を入れる口は API に無い。初めの中身は、server の binary の副命令 `import` で、用語集 1 つずつ取り込む。打つのは、container を起こす決まったメンバー。server は動いたままでよい。

```sh
container exec -i glossary-server.box /glossary-server import --glossary example --display-name '見本の用語集' --description '作り物の用語集。' - < example.json
curl -s http://127.0.0.1:8815/api/glossaries/example/terms     # 取り込んだ用語が読めるか
```

- 取り込む file は、用語の並びの JSON（`fullyQualifiedName`・`name`・`displayName`・`status`・`version`・`synonyms`・`description` の 7 欄）。`-` は標準入力（動かす image は空で、file を中へ写す道具が無いため）。`--display-name` を書かなければ用語集の名を使い、`--description` を書かなければ空にする。
- 用語は、file の `version` の番号のまま入る（取り込み元のバージョンを引き継ぐ）。
- **状態が `Approved` でない項が 1 つでも在れば、何も書かずに止まり、その項を全て挙げる。**読む口に出るのは承認された文だけなので、承認前の文を正本として入れない。その項は、取り込み元で承認されたバージョンの文に直してから取り込む。
- 決まりに合わない項（FQN が `<用語集>.<name>` でない・読めないバージョン・長すぎる字・同じ名が 2 つ）や、知らない欄が在る時も、何も書かずに止まる。
- 表示名・説明・別名に、書けない字（制御字・見えない字など。[提案と承認](proposals.md#書けない字) の決まりと同じ）が 1 つでも在れば、何も書かずに止まり、その項と字の符号を挙げる。取り込み元の文から除いてから取り込む。
- 取り込みは、用語集 1 つに 1 度。もう在る用語集には取り込めない（取り込んだ後の直しは、提案と承認でする）。

## 控えを取る

**バージョンを上げる前と、volume に触る前**に取る。動かしたまま取れる（`GET /api/backup`。定義の外の手の道）。

```sh
mkdir -p -m 700 ~/glossary-server-backups
B=~/glossary-server-backups/glossary-server-$(date +%Y%m%d-%H%M).db
(umask 077 && curl -fsS -o "$B" http://127.0.0.1:8815/api/backup)
sqlite3 "$B" 'select count(*) from term_revisions'    # 開けて、用語のバージョンの数が合うか
```

- 置き場は `~/glossary-server-backups/`（無ければ本人だけが入れる 700 で作る）。file は `umask 077` で、作る時から本人だけが読める 600 にする（中身は用語集と用語の全てのバージョン・提案と承認の記録）。
- 名に日時を入れるのは、取り直した時に前の物を上書きしないため。
- 控えは、repo・CI・共有の folder に置かない。

## 控えから戻す

volume を失った・DB が壊れた時。戻す間、用語を読めない。

```sh
container stop glossary-server.box
container run --rm \
  -v glossary-server-data-v1:/data -v "$HOME/glossary-server-backups:/in:ro" \
  public.ecr.aws/docker/library/rust:1.100.0-alpine \
  sh -c 'rm -f /data/glossary-server.db-wal /data/glossary-server.db-shm && cp /in/glossary-server-<日時>.db /data/glossary-server.db'
container start glossary-server.box
```

- 動かす image は空で `cp` も無いので、file を volume に入れる時だけ、shell のある image を借りる（上は `Containerfile` の build の段と同じ物。何でもよい）。
- 入れた file の形は、server が開く時に 600 に直す。
- 起こしたら「確かめる」をし、`curl -s 'http://127.0.0.1:8815/api/glossaries'` で用語集の一覧を見る。
- 控えが無ければ、空の volume で起こし、用語集を取り込み直す（取り込んだ後のバージョンの履歴と、提案と承認の記録は戻らない）。

## volume を消す

> [!CAUTION]
> `container volume rm glossary-server-data-v1` は、**用語集・用語・バージョンの履歴・提案と承認の記録の全てを消す**。戻せるのは、前に取った写しからだけ。
