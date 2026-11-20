-- The attendee names a transcript shows, beside the transcript. The library list reads this
-- small column, so a page no longer loads every transcript's whole JSON.
ALTER TABLE meeting_transcripts
  ADD COLUMN attendee_names jsonb NOT NULL
    GENERATED ALWAYS AS (
      jsonb_path_query_array(transcript, '$.attendees[*].name ? (@.type() == "string")')
    ) STORED;
