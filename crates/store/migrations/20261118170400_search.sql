-- Full-text search over observations and meeting titles (decision 31). Derived: rebuildable
-- from the rows it points at. Config 'simple' does not stem, as mrec's FTS5 unicode61.
CREATE TABLE search_documents (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  field text NOT NULL CHECK (field IN ('title', 'observation')),
  meeting_id uuid UNIQUE REFERENCES meetings (id),
  observation_id uuid UNIQUE REFERENCES observations (id),
  body text NOT NULL,
  tsv tsvector GENERATED ALWAYS AS (to_tsvector('simple', body)) STORED,
  CHECK ((field = 'title') = (meeting_id IS NOT NULL)),
  CHECK ((field = 'observation') = (observation_id IS NOT NULL)),
  CHECK (meeting_id IS NULL OR observation_id IS NULL)
);

CREATE INDEX search_documents_tsv ON search_documents USING gin (tsv);
