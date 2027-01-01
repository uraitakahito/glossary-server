// ci/check-sql.sh が当てるべき SQL（CI が「落ちる」ことを見る。build には入らない）。
const A: &str = "update term_revisions set description = 'x' where name = 'sample-term'";
const B: &str = "DELETE FROM proposals where id = 'p-1'";
const C: &str = "insert or replace into glossaries(name, created_by, created_at) values('example', 'a', 'b')";
const D: &str = "Replace Into decisions(proposal) values('p-1')";
const E: &str = "insert into meta(name, value, updated_at) values('n', 'v', 't') on conflict(name) do
    update set value = excluded.value";
const F: &str = "update
    glossary_revisions
    set description = 'v'";
