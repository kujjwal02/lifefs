-- The pipeline version whose deploy probed this transcript's unreadable bodies and found no better
-- reading. A deploy skips a transcript already probed under its version, so a body no parser reads
-- costs one reparse per version, not one per deploy. A new transcript row starts unprobed.
ALTER TABLE meeting_transcripts ADD COLUMN probed_pipeline_version text;
