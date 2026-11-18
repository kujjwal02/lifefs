-- The ledger digest of a secret record is a keyed HMAC, not the SHA-256 the first import
-- migration describes. Recorded on the column, since an applied migration cannot change.
COMMENT ON COLUMN import_records.content_sha256 IS
  'SHA-256 of the record content. For a secret: HMAC-SHA256 of kind, subject and value under an HKDF subkey of the secrets key (info "lifefs import ledger"), so the ledger reveals nothing about the value.';
