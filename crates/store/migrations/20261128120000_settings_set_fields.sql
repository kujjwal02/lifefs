-- The settings fields a lifefs settings command wrote, by `SettingsField::as_str` (decision 100).
-- The mc import merge keeps a marked field, even one that holds its default, and fills a field
-- with no marker that holds its default.
--
-- The existing row gets no markers. Nothing proves which of its fields a lifefs command wrote:
-- earlier imports wrote the same document, and the settings rows of the import ledger are gone
-- (20261127120000). With no marker, a field that holds a value other than its default stays on
-- import, so no value the owner chose before this migration is replaced. A default-valued field
-- the owner chose before it is filled from mc; setting it again through lifefs marks it.
ALTER TABLE settings ADD COLUMN set_fields text[] NOT NULL DEFAULT '{}';
