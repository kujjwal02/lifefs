# End-to-end drivers

`just e2e meet` and `just e2e huddle` run a real call through patchrome and check the pipeline.
`just e2e audio` renders the spoken script. `just e2e assert tools/e2e/fixtures/meet-evidence.json`
evaluates saved evidence. Neither needs an account.

## Accounts

- Host profile (default `lifefs-host`): a patchrome profile signed in as the owner, with the lifefs
  extension loaded. The owner's account is the host, never the bot.
- Bot profile (default `lifefs-bot`): a patchrome debug profile signed in as a second Google test
  account. Debug mode gives the driver `cdp`, which installs the fake microphone before Meet loads.
- Logins live in patchrome's profile folders. Never save a login or state file in this repo.

```sh
npx -y patchrome@latest profile create lifefs-bot --mode debug
npx -y patchrome@latest --profile lifefs-bot login https://meet.google.com --until 'https://meet.google.com/*'
npx -y patchrome@latest --profile lifefs-host login https://meet.google.com --until 'https://meet.google.com/*'
```

## What the run needs

- macOS (`say`, `afconvert`).
- `lifefs` on PATH, or `LIFEFS_BIN`, with `check-quotes`, `reprocess` and `observations stats`, each
  taking `--json`. The run stops at preflight when one is missing.
- The lifefs desktop app and server running, and the notes folder set (`--notes-dir`).

Reports go to `.scratch/<UTC date>-e2e/<kind>-<run>.json`. Console times are IST.
Known Meet traps: `docs/port/meeting-capture-spec.md` F28.
