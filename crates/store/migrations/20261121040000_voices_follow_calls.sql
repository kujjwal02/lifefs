-- Decision 67: erasing a call deletes the voices taken from it. A voiceprint and its enrolment
-- both name the call, and both go when the call row is deleted.
-- Decision 66: a person's score is the average of their stored voices, each weighted by the time
-- the speaker spoke in its meeting (capped at 60 s in code), and a voice match alone sets no
-- label.

-- A voice taken from a call that no longer exists follows the rule too.
delete from voiceprints v
where not exists (
  select 1 from voice_enrollments e join calls c on c.id = e.call_id where e.voiceprint_id = v.id
);
delete from voice_enrollments e where not exists (select 1 from calls c where c.id = e.call_id);

alter table voice_enrollments
  add constraint voice_enrollments_call_id_fkey
  foreign key (call_id) references calls (id) on delete cascade;
create index voice_enrollments_call_id on voice_enrollments (call_id);

-- The voiceprint names its call as well as its enrolment, so the call's delete reaches it
-- directly: the enrolment references the voiceprint, not the other way round.
alter table voiceprints add column call_id uuid references calls (id) on delete cascade;
update voiceprints v set call_id = e.call_id from voice_enrollments e where e.voiceprint_id = v.id;
alter table voiceprints alter column call_id set not null;
create index voiceprints_call_id on voiceprints (call_id);

-- How long the speaker spoke in the call the voice came from. A voice stored before this column
-- counts as a full meeting.
alter table voice_enrollments
  add column spoken_ms bigint not null default 60000 check (spoken_ms >= 0);
alter table voice_enrollments alter column spoken_ms drop default;

-- A label set by the voice score alone becomes the suggestion the rule now gives.
update speakers set identity = 'suggested', updated_at = now() where identity = 'auto_labelled';

-- Nothing writes `auto_labelled` now, so the checks refuse it.
alter table speakers drop constraint speakers_identity_check;
alter table speakers add constraint speakers_identity_check check (
  identity in ('unassigned', 'suggested', 'confirmed', 'marked_unknown')
);
alter table speakers drop constraint speakers_identity_columns;
alter table speakers add constraint speakers_identity_columns check (
  (identity = 'unassigned' and person_id is null and suggested_name is null)
  or (identity = 'suggested' and person_id is not null and suggested_name is null)
  or (identity = 'suggested' and person_id is null and suggested_name is not null
      and btrim(suggested_name) <> '')
  or (identity = 'confirmed' and person_id is not null and suggested_name is null)
  or (identity = 'marked_unknown' and person_id is null and suggested_name is null)
);
