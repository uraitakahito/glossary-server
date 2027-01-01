-- glossary-server の表。用語の中身はこの DB にだけ置く（repo にも記録にも写さない）。
-- 時刻は glossary-server の字（UTC・ミリ秒まで・24 字。src/db.rs の stamp）。
--
-- 正本は「足すだけ」の表で持つ: 用語集・用語集の版・用語の版・提案・決めは、行を足すだけで、書き替えも消しもしない
-- （下の trigger が断り、ci/check-sql.sh が source に書き替えの SQL が無い事を見る）。今の正本は、いちばん新しい版の行。

-- server の覚え書き（取り込みを済ませた印など）。値は JSON の字。この表だけは書き替えてよい。
create table meta (
    name text primary key,
    value text not null,
    updated_at text not null
) strict;

-- 用語集。名は作った後に替わらない。表示名と説明は glossary_revisions に持つ。
create table glossaries (
    name text primary key,
    -- 作った主体（`user:idp/<sub>`。取り込みは `system:import`）。
    created_by text not null,
    created_at text not null
) strict;

-- 提案（用語を作る・直す・消す・戻す、用語集の表示名と説明を直す）。提案だけでは正本は替わらない。
create table proposals (
    id text primary key,
    glossary text not null references glossaries (name),
    kind text not null check (kind in ('term_create', 'term_update', 'term_delete', 'term_restore', 'glossary_update')),
    -- 用語の名（用語集を直す提案では null）。
    term text,
    -- もとにした版（用語は 10 倍の整数の版、用語集は版の番号。用語を作る提案では null）。
    base_version integer,
    -- 提案する中身（消す提案では null）。synonyms は JSON の配列の字。
    display_name text,
    description text,
    synonyms text,
    reason text not null,
    -- 出した主体（IdP の sub・利用者の名・発行元）と、名乗りの添え書き（確かめない）。
    proposer_subject text not null,
    proposer_username text not null,
    proposer_issuer text not null,
    proposer_note text,
    created_at text not null,
    check ((kind = 'glossary_update') = (term is null))
) strict;

-- 決め（承認・却下・取り下げ）。提案 1 つに 1 つまで（主キー）。
create table decisions (
    proposal text primary key references proposals (id),
    outcome text not null check (outcome in ('approved', 'rejected', 'withdrawn')),
    decider_subject text not null,
    decider_username text not null,
    decider_issuer text not null,
    comment text,
    -- 承認でできた版（用語は 10 倍の整数の版、用語集は版の番号）。承認のほかは null。
    result_version integer,
    created_at text not null,
    check ((outcome = 'approved') = (result_version is not null))
) strict;

-- 用語集の版（表示名と説明）。いちばん新しい版が今の正本。
create table glossary_revisions (
    glossary text not null references glossaries (name),
    revision integer not null check (revision >= 1),
    display_name text not null,
    description text not null,
    -- 出どころ: 取り込み・用語集を作った時・承認された提案。
    source text not null check (source in ('import', 'create', 'proposal')),
    proposal text references proposals (id),
    -- 決めた主体（取り込みは `system:import`）。
    decided_by text not null,
    created_at text not null,
    primary key (glossary, revision),
    check ((source = 'proposal') = (proposal is not null))
) strict;

-- 用語の版。いちばん新しい版が今の正本で、その版が消した印を持てば、用語は今は無い。
create table term_revisions (
    glossary text not null references glossaries (name),
    name text not null,
    -- 版の 10 倍の整数（0.3 は 3）。字にするのは glossary_core の Version だけ。
    version integer not null check (version >= 1),
    display_name text not null,
    description text not null,
    -- JSON の配列の字。
    synonyms text not null,
    deleted integer not null check (deleted in (0, 1)),
    source text not null check (source in ('import', 'proposal')),
    proposal text references proposals (id),
    decided_by text not null,
    created_at text not null,
    primary key (glossary, name, version),
    check ((source = 'proposal') = (proposal is not null))
) strict;

-- 足すだけの表は、書き替えと消しを断る。
create trigger glossaries_no_update before update on glossaries begin select raise(abort, 'append-only: glossaries'); end;
create trigger glossaries_no_delete before delete on glossaries begin select raise(abort, 'append-only: glossaries'); end;
create trigger proposals_no_update before update on proposals begin select raise(abort, 'append-only: proposals'); end;
create trigger proposals_no_delete before delete on proposals begin select raise(abort, 'append-only: proposals'); end;
create trigger decisions_no_update before update on decisions begin select raise(abort, 'append-only: decisions'); end;
create trigger decisions_no_delete before delete on decisions begin select raise(abort, 'append-only: decisions'); end;
create trigger glossary_revisions_no_update before update on glossary_revisions begin select raise(abort, 'append-only: glossary_revisions'); end;
create trigger glossary_revisions_no_delete before delete on glossary_revisions begin select raise(abort, 'append-only: glossary_revisions'); end;
create trigger term_revisions_no_update before update on term_revisions begin select raise(abort, 'append-only: term_revisions'); end;
create trigger term_revisions_no_delete before delete on term_revisions begin select raise(abort, 'append-only: term_revisions'); end;
