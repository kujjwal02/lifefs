-- Devices, API tokens (decision 29) and sealed secrets (decisions 14, 28).
CREATE TABLE devices (
  id uuid PRIMARY KEY,
  name text NOT NULL CHECK (name <> ''),
  created_at timestamptz NOT NULL DEFAULT now()
);

-- Only the SHA-256 of a token is stored. A token is 32 random bytes, so a slow hash adds nothing.
CREATE TABLE api_tokens (
  id uuid PRIMARY KEY,
  scopes text[] NOT NULL CHECK (
    cardinality(scopes) > 0
    AND scopes <@ ARRAY['device', 'admin', 'agent_read', 'agent_control']::text[]
  ),
  device_id uuid REFERENCES devices (id),
  label text NOT NULL CHECK (label <> ''),
  secret_sha256 bytea NOT NULL UNIQUE CHECK (octet_length(secret_sha256) = 32),
  created_at timestamptz NOT NULL DEFAULT now(),
  revoked_at timestamptz,
  CHECK (('device' = ANY (scopes)) = (device_id IS NOT NULL))
);

-- The store keeps sealed bytes only. Sealing and the key file belong to lifefs-settings, whose
-- SecretKind lists these kinds. XChaCha20-Poly1305: a 24-byte nonce, a 16-byte tag at the end.
CREATE TABLE secrets (
  kind text NOT NULL CHECK (kind IN (
    'google_client_secret', 'google_refresh_token', 'drive_refresh_token', 'llm_api_key',
    'transcription_api_key'
  )),
  -- The account a secret belongs to, or '' when a kind has one secret.
  subject text NOT NULL,
  nonce bytea NOT NULL CHECK (octet_length(nonce) = 24),
  ciphertext bytea NOT NULL CHECK (octet_length(ciphertext) > 16),
  created_at timestamptz NOT NULL DEFAULT now(),
  updated_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (kind, subject)
);

-- The one settings document. A write names the revision it read, so a stale write changes
-- nothing.
CREATE TABLE settings (
  id boolean PRIMARY KEY DEFAULT true CHECK (id),
  revision bigint NOT NULL CHECK (revision > 0),
  document jsonb NOT NULL,
  updated_at timestamptz NOT NULL DEFAULT now()
);
