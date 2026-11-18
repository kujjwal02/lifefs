-- Call folders: the STT reply cache and where each media file is (cutover section 3). Files stay
-- in place until cutover stage 6. `call_folder` is the call id, equal to a meeting's stream key.

-- One file of a call folder's stt/, so history never goes to the provider again.
CREATE TABLE stt_replies (
  call_folder text NOT NULL CHECK (call_folder <> ''),
  file_name text NOT NULL CHECK (file_name <> ''),
  artifact text NOT NULL CHECK (artifact IN ('window_reply', 'clip_reply', 'choice', 'coherence')),
  window_index integer CHECK (window_index >= 0),
  side text CHECK (side IN ('mic', 'remote')),
  -- The cache key of a reply: provider and options, the samples sent, the audio file sent.
  request_key text,
  -- Null for a reply saved before mc recorded it.
  samples_sha256 bytea CHECK (octet_length(samples_sha256) = 32),
  audio_sha256 bytea CHECK (octet_length(audio_sha256) = 32),
  raw text NOT NULL,
  content_sha256 bytea NOT NULL CHECK (octet_length(content_sha256) = 32),
  imported_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (call_folder, file_name),
  CHECK ((artifact = 'window_reply') = (window_index IS NOT NULL)),
  CHECK ((artifact IN ('window_reply', 'clip_reply')) = (side IS NOT NULL)),
  CHECK (artifact IN ('window_reply', 'clip_reply') OR request_key IS NULL),
  CHECK ((request_key IS NULL) = (audio_sha256 IS NULL)),
  CHECK (request_key IS NOT NULL OR samples_sha256 IS NULL)
);

-- mc's drive.json state of a call folder.
CREATE TABLE call_archives (
  call_folder text PRIMARY KEY CHECK (call_folder <> ''),
  archive text NOT NULL CHECK (archive IN ('local_only', 'uploading', 'uploaded', 'media_deleted')),
  media_deleted_at timestamptz,
  recorded_at timestamptz NOT NULL DEFAULT now(),
  CHECK ((archive = 'media_deleted') = (media_deleted_at IS NOT NULL))
);

CREATE TABLE media_files (
  call_folder text NOT NULL REFERENCES call_archives (call_folder),
  -- Under the call folder, `/`-separated, such as `001-video/00042.m4s`.
  relative_path text NOT NULL CHECK (relative_path <> ''),
  role text NOT NULL CHECK (role IN (
    'mic_stem', 'remote_stem', 'call_video', 'video_fragment', 'video_init', 'video_playlist',
    'audio_manifest', 'video_manifest', 'finalize_record', 'drive_record', 'first_seen_record'
  )),
  placement text NOT NULL
    CHECK (placement IN ('local', 'drive', 'local_and_drive', 'in_video_mix')),
  local_size_bytes bigint CHECK (local_size_bytes >= 0),
  drive_account text,
  drive_file_id text,
  drive_name text,
  drive_size_bytes bigint CHECK (drive_size_bytes >= 0),
  drive_md5 text,
  drive_web_view_link text,
  PRIMARY KEY (call_folder, relative_path),
  CHECK ((placement IN ('local', 'local_and_drive')) = (local_size_bytes IS NOT NULL)),
  CHECK (
    (placement IN ('drive', 'local_and_drive'))
    = (drive_account IS NOT NULL AND drive_file_id IS NOT NULL AND drive_name IS NOT NULL
       AND drive_size_bytes IS NOT NULL AND drive_md5 IS NOT NULL)
  ),
  CHECK (drive_file_id IS NOT NULL OR drive_web_view_link IS NULL)
);
