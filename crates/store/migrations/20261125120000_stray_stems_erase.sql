-- Decision 97: the call folders of a purged meeting that no media record names, such as the stems
-- of a call that never finalized or a second capture. The meeting purge records the call's
-- capture window here when it marks the meeting purged, without waiting for a Mac. The
-- purge-due reply lists every row on every poll, and a desktop erases each call folder of
-- `call_key` whose start falls in [capture_from, capture_to]. No report comes back: a Mac that
-- never held the stems finds no folder, and a repeat erase finds nothing.
CREATE TABLE stray_stems_erases (
  meeting_id uuid PRIMARY KEY REFERENCES meetings (id),
  call_key text NOT NULL CHECK (call_key <> ''),
  capture_from timestamptz NOT NULL,
  capture_to timestamptz NOT NULL,
  listed_at timestamptz NOT NULL DEFAULT now(),
  CHECK (capture_from <= capture_to)
);
