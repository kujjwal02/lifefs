-- Decision 58: forgetting a person's voice erases that person's voice vectors from the stored
-- Diarization observations. This is the one case where an observation's bytes change after the
-- write. Each row records one erased vector: which observation, which speaker number, and when.
-- No vector, name or text is kept here.
create table observation_voice_redactions (
  observation_id uuid not null references observations (id),
  speaker smallint not null check (speaker between 0 and 255),
  redacted_at timestamptz not null default now(),
  primary key (observation_id, speaker)
);
