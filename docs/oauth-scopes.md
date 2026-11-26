# OAuth scopes

Every Google scope lifefs asks for. `crates/sources/google-calendar/src/scopes.rs` names each one
once. A new scope gets a row here in the change that adds it.

| Scope | Use that needs it | What it enables | Routes that narrow a token to it | Google verification cost |
|---|---|---|---|---|
| `calendar.events.readonly` | Calendar | The calendar source reads events to match meetings | The calendar source's sync only | Sensitive scope: Google's app verification before a public release, no security assessment |
| `drive.file` | Drive playback; the recordings keeper | The Drive archive creates and reads its own folders and files; the stream route reads a lifefs-archived file | `POST /google/drive/token`; the stream route for an archived call | Not sensitive: no verification beyond the basic consent screen |
| `drive.readonly` | Drive playback | The stream route reads a recording meeting-capture uploaded, which `drive.file` cannot read (decision 107) | The stream route for an imported meeting only | Restricted scope: Google's verification and a yearly CASA security assessment before a public release |

Every sign-in also asks `openid` and `email`, to read the account's address.

## One sign-in, one token

A Google account has two uses, Calendar and Drive playback, and one account may keep recordings.
`crates/google-accounts/src/uses.rs` maps each use to its scopes:

- Calendar needs `calendar.events.readonly`.
- Drive playback needs `drive.file` and `drive.readonly`.
- The recordings keeper needs `drive.file`.

One sign-in asks the scopes of every use it names. The consent URL sets
`include_granted_scopes=true`, so Google adds the scopes the account granted this client before.
The account's one refresh token, `google_refresh_token`, then holds every scope. A request
narrows its access token to the one scope it needs.

An account migrated from the old split Drive sign-in also keeps its Drive token,
`drive_refresh_token`. A request takes the account's own token when it holds the scope, else that
Drive token. The account's next sign-in replaces both with one token.

## Stored grants

The store keeps the scopes of each grant in `google_account_grants`, per account and token kind.
A use is `needs_sign_in` with `missing_scope` when the account's grants lack one of its scopes.
Each grant records whether its scopes are Google's reply or assumed from older data; the server
checks each assumed grant with one refresh at start. A grant row goes with its token's secret, so a
change of OAuth client deletes every grant row with its token.

## Revoking

Removing an account in lifefs revokes its tokens at Google. The owner can also revoke lifefs at
`myaccount.google.com/connections`. The next token request then gets `invalid_grant`, and the use
shows as needing a sign-in.
