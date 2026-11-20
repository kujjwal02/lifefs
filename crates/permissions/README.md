# lifefs-permissions

macOS privacy states, explicit requests, and the login item. Lifted from mrec `crates/permissions`.

- `Permissions::with_capture_helper(marker, capture_helper)` builds the service. `marker` is an
  absolute file path inside a 0700 folder the app created. `capture_helper` is the path of the
  `lifefs-capture` binary.
- `statuses()` and `status(permission)` never prompt. Poll them freely.
- `request(permission)` runs only on a user click. It calls the macOS API, records the ask in the
  marker file, and opens the Settings pane when a repeat ask is still not granted.
- System audio has no request API. Its request runs `lifefs-capture request-system-audio`, which
  opens the tap alone for 1 s. The privacy record then gives the answer; the helper's line is the
  fallback when the record cannot be read.
- System audio, screen recording, Accessibility and Input Monitoring are read by a short-lived
  child of the app binary, because macOS keeps a process's first answer for its life. The app's
  `main` must answer `--privacy-records` first; see `is_record_reader` and `read_records_with`.
- `login_item_status()` and `set_login_item(enabled)` need the signed app bundle with id
  `app.lifefs.desktop`. Elsewhere they return `Error::AppBundleRequired`, as do notification reads.

Do not run the tests in `tests/live.rs` or any request from a terminal: macOS attributes a prompt
to the terminal app.
