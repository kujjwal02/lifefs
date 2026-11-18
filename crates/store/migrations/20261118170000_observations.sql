-- Layer 1: immutable facts from one source. Re-ingest is a no-op by (source_id, external_id) and
-- the content hash. A changed payload is recorded as a conflict and never applied.
CREATE TABLE observations (
  id uuid PRIMARY KEY,
  source_kind text NOT NULL
    CHECK (source_kind IN ('meet', 'slack-huddle', 'transcriptonic', 'mc-legacy')),
  -- One instance per kind in phase 1, so the id equals the kind.
  source_id text NOT NULL CHECK (source_id <> ''),
  external_id text NOT NULL CHECK (external_id <> ''),
  -- The stream the observation belongs to, such as a call's log stem.
  stream_key text NOT NULL CHECK (stream_key <> ''),
  observed_at timestamptz NOT NULL,
  received_at timestamptz NOT NULL DEFAULT now(),
  content_sha256 bytea NOT NULL CHECK (octet_length(content_sha256) = 32),
  -- The exact bytes the source sent; the hash covers these.
  raw bytea NOT NULL,
  body jsonb NOT NULL,
  UNIQUE (source_id, external_id)
);

CREATE INDEX observations_stream ON observations (source_id, stream_key, observed_at);

CREATE TABLE observation_conflicts (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  observation_id uuid NOT NULL REFERENCES observations (id),
  offered_sha256 bytea NOT NULL CHECK (octet_length(offered_sha256) = 32),
  seen_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (observation_id, offered_sha256)
);
