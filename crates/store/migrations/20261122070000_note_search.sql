-- Full-text search over meeting notes for the MCP `search_meetings` tool. An expression index:
-- a note edit writes no index row of its own, and a purge that deletes the revisions leaves
-- nothing behind. The expression must match the one in `Store::search_notes`.
CREATE INDEX note_revisions_search ON note_revisions USING gin (to_tsvector('simple', markdown));
