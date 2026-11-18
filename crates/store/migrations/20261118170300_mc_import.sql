-- What `lifefs import mc` writes besides observations and jobs (cutover section 3). The
-- ImportSink impl writes these; the record shapes come from lifefs-import-mc.

-- One row per imported record key, with the record's content digest. A second import of the
-- same digest is `Unchanged`; another digest is a conflict and never an overwrite. For a
-- secret the digest is SHA-256 of kind, subject and value, which reveals nothing of a long
-- random token.
CREATE TABLE import_records (
  namespace text NOT NULL CHECK (namespace <> ''),
  record_id text NOT NULL CHECK (record_id <> ''),
  record_kind text NOT NULL CHECK (record_kind IN (
    'meet-line', 'huddle-line', 'transcriptonic-payload', 'calendar-match-observation',
    'legacy-meeting', 'calendar-match', 'extraction', 'stt-cache-entry', 'media-index',
    'projection', 'tombstone', 'settings', 'secret'
  )),
  content_sha256 bytea NOT NULL CHECK (octet_length(content_sha256) = 32),
  imported_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (namespace, record_id)
);

-- A record offered again with another digest. The stored record stays.
CREATE TABLE import_conflicts (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  namespace text NOT NULL,
  record_id text NOT NULL,
  offered_sha256 bytea NOT NULL CHECK (octet_length(offered_sha256) = 32),
  offered_at timestamptz NOT NULL DEFAULT now(),
  FOREIGN KEY (namespace, record_id) REFERENCES import_records (namespace, record_id)
);

-- The meeting-capture row behind a meeting. Title, start and stream key are on `meetings`.
CREATE TABLE legacy_mc_meetings (
  meeting_id uuid PRIMARY KEY REFERENCES meetings (id),
  legacy_mc_id bigint NOT NULL UNIQUE,
  input_kind text NOT NULL
    CHECK (input_kind IN ('browser-call-log', 'slack-huddle-log', 'transcriptonic-payload')),
  -- Under the mc data folder, such as `browser-calls/<stem>.jsonl`.
  input_file text NOT NULL CHECK (input_file <> ''),
  mc_created_at timestamptz NOT NULL,
  mc_updated_at timestamptz NOT NULL,
  imported_at timestamptz NOT NULL DEFAULT now()
);

-- mc's extraction_json as written. It is not reproducible, so it is never recomputed.
CREATE TABLE legacy_extractions (
  meeting_id uuid PRIMARY KEY REFERENCES legacy_mc_meetings (meeting_id),
  provider text NOT NULL CHECK (provider IN ('claude-code/sonnet')),
  pipeline_version text NOT NULL CHECK (pipeline_version <> ''),
  extraction_json text NOT NULL
);

-- The calendar match mc made, frozen. The event snapshot is the mc-legacy observation.
CREATE TABLE calendar_matches (
  meeting_id uuid PRIMARY KEY REFERENCES legacy_mc_meetings (meeting_id),
  observation_external_id text NOT NULL,
  outcome text NOT NULL CHECK (outcome IN ('matched', 'no_event')),
  account text,
  event_id text,
  title text,
  CHECK ((outcome = 'matched') = (account IS NOT NULL AND event_id IS NOT NULL)),
  CHECK (outcome = 'matched' OR title IS NULL)
);
