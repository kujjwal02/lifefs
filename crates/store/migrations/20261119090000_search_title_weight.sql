-- A title match outranks a body match. Titles carry tsvector weight A and observation text weight
-- D, so `ts_rank_cd` with its default weights {0.1, 0.2, 0.4, 1.0} scores one title hit ten times
-- one body hit. A generated column's expression cannot be altered before Postgres 17, so the
-- column and its index are made again.
ALTER TABLE search_documents DROP COLUMN tsv;

ALTER TABLE search_documents ADD COLUMN tsv tsvector GENERATED ALWAYS AS (
  setweight(
    to_tsvector('simple', body),
    CASE field WHEN 'title' THEN 'A'::"char" WHEN 'observation' THEN 'D'::"char" END
  )
) STORED;

CREATE INDEX search_documents_tsv ON search_documents USING gin (tsv);
