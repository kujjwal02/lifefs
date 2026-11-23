-- `vault_dir` left the settings document (decision 101): lifefs never touches mc's notes, so
-- nothing reads mc's vault folder after the import, which takes it from mc's own settings file.
-- The document refuses unknown fields, so the key and its set marker are removed here.
UPDATE settings
SET document = document - 'vault_dir',
    set_fields = array_remove(set_fields, 'vault_dir'),
    revision = revision + 1,
    updated_at = now()
WHERE document ? 'vault_dir' OR 'vault_dir' = ANY(set_fields);
