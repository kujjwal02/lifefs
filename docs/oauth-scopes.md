# OAuth scopes

Every Google scope lifefs asks for. `crates/sources/google-calendar/src/scopes.rs` names each one
once. A new scope gets a row here in the change that adds it.

| Scope | Sign-in that asks it | What it enables | Routes that narrow a token to it | Google verification cost |
|---|---|---|---|---|
| `calendar.events.readonly` | `lifefs sources sign-in google-calendar` | The calendar source reads events to match meetings | The calendar source's sync only | Sensitive scope: Google's app verification before a public release, no security assessment |
| `drive.file` | `lifefs sources sign-in google-drive` | The Drive archive creates and reads its own folders and files; the stream route reads a lifefs-archived file | `POST /google/drive/token`; the stream route for an archived call | Not sensitive: no verification beyond the basic consent screen |
| `drive.readonly` | `lifefs sources sign-in google-drive` | The stream route reads a recording meeting-capture uploaded, which `drive.file` cannot read (decision 107) | The stream route for an imported meeting only | Restricted scope: Google's verification and a yearly CASA security assessment before a public release |

## Stored grants

The Drive sign-in stores the scopes Google granted in `drive_grant_scopes`, keyed by account.
`GET /google/drive/stream-access` reads that row. A grant with no row, or without
`drive.readonly`, is `needs_sign_in`. The calendar sign-in stores no scopes: it uses only one.

## Revoking

The owner revokes lifefs at `myaccount.google.com/connections`. The next token request gets
`invalid_grant`, and Settings shows the Drive row as "Sign in needed".
