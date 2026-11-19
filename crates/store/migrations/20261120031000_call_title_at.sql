-- When the call's title was said. Two `titled` lines can arrive out of order (two tabs, a
-- backlog upload), so the title said last wins, not the one stored last. NULL for a title from
-- the start line or none: any `titled` replaces it.
ALTER TABLE calls ADD COLUMN title_at timestamptz;
