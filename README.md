# glossary-server

用語集（glossary）の正本を持つサーバー。用語とそのバージョンの履歴を SQLite に持ち、直しは提案と承認を通してだけ正本に入る。API は Smithy で定める。用語の中身はこの repo には入らない（手元の container の volume にだけ置く）。作りかけです。

A server that holds the source of truth for glossaries. It keeps terms and their revision history in SQLite, and changes reach the source of truth only through a proposal and an approval. The API is defined in Smithy. The terms themselves never enter this repository (they live only in a local container volume). Work in progress.
