-- People the owner knows, the speakers of each call, and the voices the owner chose to remember.
-- A call's own voice vectors stay in its Diarization observation. `voiceprints` gets a row only
-- when the owner assigns a speaker and asks to remember the voice.

create extension if not exists vector;

create table people (
  id uuid primary key,
  display_name text not null check (btrim(display_name) <> ''),
  created_at timestamptz not null default now()
);

create table speakers (
  call_id uuid not null references calls (id) on delete cascade,
  speaker smallint not null check (speaker between 0 and 255),
  identity text not null check (
    identity in ('unassigned', 'suggested', 'auto_labelled', 'confirmed', 'marked_unknown')
  ),
  -- Set for suggested (voice match), auto_labelled and confirmed.
  person_id uuid references people (id) on delete set null,
  -- Set for suggested by the name agent, when no person is known yet.
  suggested_name text,
  updated_at timestamptz not null default now(),
  primary key (call_id, speaker),
  -- One identity allows exactly one column shape. A person delete that would null the person of
  -- an auto_labelled or confirmed speaker fails here: the caller resets those speakers first.
  constraint speakers_identity_columns check (
    (identity = 'unassigned' and person_id is null and suggested_name is null)
    or (identity = 'suggested' and person_id is not null and suggested_name is null)
    or (identity = 'suggested' and person_id is null and suggested_name is not null
        and btrim(suggested_name) <> '')
    or (identity = 'auto_labelled' and person_id is not null and suggested_name is null)
    or (identity = 'confirmed' and person_id is not null and suggested_name is null)
    or (identity = 'marked_unknown' and person_id is null and suggested_name is null)
  )
);

create index speakers_person_id on speakers (person_id) where person_id is not null;

create table voiceprints (
  id uuid primary key,
  person_id uuid not null references people (id) on delete cascade,
  model text not null,
  embedding vector(512) not null,
  created_at timestamptz not null default now()
);

create index voiceprints_person_id on voiceprints (person_id);

create table voice_enrollments (
  id uuid primary key,
  voiceprint_id uuid not null references voiceprints (id) on delete cascade,
  person_id uuid not null references people (id) on delete cascade,
  call_id uuid not null,
  speaker smallint not null,
  enrolled_at timestamptz not null default now(),
  unique (person_id, call_id, speaker)
);

create table speaker_aliases (
  call_id uuid not null references calls (id) on delete cascade,
  alias_speaker smallint not null,
  canonical_speaker smallint not null,
  created_at timestamptz not null default now(),
  primary key (call_id, alias_speaker),
  check (alias_speaker <> canonical_speaker)
);
