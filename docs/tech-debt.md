# Tech debt

Work deferred to keep the happy path moving. Each row names what is missing, what fails today
and where it was found. The hardening phase works through this list. Plans stay in `docs/` and
are not published.

| Area | Deferred work | What happens today | Found in |
|---|---|---|---|
| Calls | An outage backlog can merge two back-to-back meetings with the same code when the next one starts before the last one's end reached the server | One call holds both meetings | Review round 10, M5 |
| Pipeline | The deploy parse probe runs inside the deploy transaction, and its panic is not caught | A slow or panicking probe holds the deploy | Review round 9, low 6 |
| Tooling | `just check` does not flag unused `.sqlx` query files; two exist (`622d18a9`, `cecd7e01`) | Stale cache files stay in the repo | Review round 10 |
| Tooling | Popup Stop and its 5 min resume window have no unattended live check | Covered only by a manual run | E5 headless run |
| Git history | Round 7 commit `3cf573d` has no body with its root cause | History lacks the reason | Review round 8, low 10 |
