-- Decision 89: a diarization line of another capture of a call that holds a forget keeps no
-- vector. Those erases are recorded too, so the desktop erases its copies, but they are no
-- forget: only a `forget` row strips another capture, so a stripped line never strips the
-- forget's own capture. Every row stored before this migration came from a forget.
alter table observation_voice_redactions
  add column cause text not null default 'forget'
  check (cause in ('forget', 'other_capture'));
alter table observation_voice_redactions alter column cause drop default;
