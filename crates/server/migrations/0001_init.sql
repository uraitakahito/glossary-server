-- glossary-server の表。用語の中身はこの DB にだけ置く（repo にも記録にも写さない）。
-- 時刻は glossary-server の字（UTC・ミリ秒まで・24 字。src/db.rs の stamp）。

-- server の覚え書き（取り込みを済ませた印など）。値は JSON の字。用語集と用語の表は、後の移行で足す。
create table meta (
    name text primary key,
    value text not null,
    updated_at text not null
) strict;
