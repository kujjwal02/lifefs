# Tech debt

Work deferred to keep the happy path moving. Each row names what is missing, what fails today
and where it was found. The hardening phase works through this list. Plans stay in `docs/` and
are not published.

| Area | Deferred work | What happens today | Found in |
|---|---|---|---|
| Pause | Raw page frames (`frame_failed`, `telemetry_frames`, `page_snapshot`) still reach the host while paused; the host stores none | The worker relays them, the host drops them | Review round 10, I1 low 5 |
| Pause | A Meet chat with no sent time falls back to "paused now", so a chat replayed after a reload is judged by arrival time | Possible stored chat from a pause if Meet omits the time | Review round 10, M9 |
| Pause | The outbox "told the server" flag on a pause switch changes in place, with no transition table | Works; the state is not an explicit lifecycle | r10-pause self-review |
| Pause | A huddle row said just before a pause change and not yet read is dropped | Up to one row lost at a pause edge | r10-pause self-review |
| Calls | An outage backlog can merge two back-to-back meetings with the same code when the next one starts before the last one's end reached the server | One call holds both meetings | Review round 10, M5 |
| Calls | The idle limit has no lower bound tied to the 60 s heartbeat; it needs a decision: a floor of 3 heartbeats, or a drill exemption | An idle limit under two heartbeats ends live calls idle; the drill runs 30 s | Review round 10, I2 low 8 |
| Calls | Settle an idle end only to an end at or after the newest line of every session with no end, with no window | `settle_idle_end` accepts ends up to two heartbeats before the last line, so a sibling that outlived a `left` by under 120 s and then died yields `left` | r10-end self-review, High |
| Calls | After a deliberate end, a line from a session with no stored end opens a new call | Its speech goes to the record only; Meet's reconnect overlay stops heartbeats, so the two-heartbeat rule can judge the session dead | r10-end self-review, High |
| Calls | One closed session state that holds the end | `add_line` reattaches a session without clearing `end_reason`, so stale ends feed the settle | r10-end self-review, Medium |
| Calls | End an idle call at `last_heard_at`, not at sweep time | A late sweep moves `ended_at` and with it the rejoin and settle windows | r10-end self-review, Medium |
| Calls | Take the heartbeat cadence from one constant through codegen | `SESSION_HEARTBEAT_MS` copies the tab and huddle cadence by hand | r10-end self-review, Medium |
| Calls | Trace a refused settle with the call id and the rejection | A refused settle leaves no log and no transition row | r10-end self-review, Medium |
| Calls | Reword the store doc of the call's session to "the session linked to the call last" | The doc says "newest line", but the query orders by link id; `CallView.session_id` is right | Review round 10, D-L8; r8-kit |
| Titles | Find why `late-title`'s `titled` PUTs after `call_ended left` never set `calls.title` | M14 is coded and `just check` is green, but the live scenario fails: the title stays NULL for 30 s | r10-title |
| Pipeline | The deploy parse probe runs inside the deploy transaction, and its panic is not caught | A slow or panicking probe holds the deploy | Review round 9, low 6; round 10, D-L5 |
| Pipeline | Make `unreadable_count` take the input observations and reuse the transcribe step's parser selection | The probe picks the parser from the first observation and skips the mixed-kinds check; no effect while inputs are uniform | Review round 10, D-L4 (unverified) |
| Tooling | `just check` does not flag unused `.sqlx` query files; two exist (`622d18a9`, `cecd7e01`) | Stale cache files stay in the repo | Review round 10 |
| Tooling | Popup Stop and its 5 min resume window have no unattended live check | Covered only by a manual run | E5 headless run |
| Tooling | `just live` does not handle `CARGO_BUILD_TARGET`, and its use of `jq` is not documented | The recipe names both in its error, with no change to the lookup | r9-deploy; review round 10, low 8 row |
| Tooling | Run a full `lifefs-review` self-review on r10-title | Covered by `just check` and the design review only | r10-title |
| Tooling | Run `/impeccable audit` on the tray uploads notice and the sources pane empty state | Neither changed screen has an audit | Review round 10, section 5; r10-pause |
| Tooling | Record live evidence for the r9-ext (1 to 8), r9-host (1 to 4) and r9-deploy (1 to 3) live steps | No evidence recorded in the round 10 range | Review round 10, section 5 (unverified) |
| Extension | End a session lost across a Chrome restart at its last event time | The session ends `page_unload` at the Chrome start time | Review round 10, I2 low 4 |
| Extension | Clear a Leave press when the host dialog closes with the controls still shown (Cancel, Escape) | Cancel, no click, then a drop ends `left` (final) and splits the meeting | Review round 10, I2 low 2; r10-end self-review, High |
| Extension | End an expired Stop `user_stopped` at `stoppedAtMs + RESUME_WINDOW_MS` in `session-recording.ts` | An expired Stop ends at the Resume time | Review round 10, I2 low 11 |
| Extension | End an `unloading` page whose controls went at the vanish time | The worker ends `tab_closed` at removal, up to 5 min late | r10-end self-review, Medium |
| Extension | Map an `unloading` page to `away unloaded` on disconnect, and give `unloading` a due time | A later close reads as a crash; a missed disconnect leaves the session attached | r10-end self-review, Medium |
| Extension | Make the rejection reason a closed enum in `HostMessage::Rejected` (`paused` or `invalid`) | The worker parses the string `"paused"` at entry | r10-title |
| Extension | Log `paused` refusals at debug and keep the `event_rejected` fault for other reasons | Every call that starts while paused logs `console.error` and records a fault for its refused `titled` | Review round 10, D-L1 |
| Huddle | Store the stopped huddle id with the reader cursor | A tray Stop of a huddle is held only in memory and is lost on restart | Review round 10, I2 low 12 |
| Huddle | Check whether Slack reuses one huddle window for another channel | If it does, the new huddle's lines join the old call under the old title | Review round 10, I3 low 10 (unverified) |
| Huddle | Match a resume cursor whose hash came from a `health` line | Such a cursor never matches; the reader resends rows after captions pass, at the cost of duplicate uploads | r10-title |
| Huddle | Gate the `started` line on the reader's capture, which includes the user's Stop | The second gate checks only the pause, so a `started` with names built just before a tray Stop uploads its names | Review round 10, D-L9 (unverified) |
| Huddle | Make `KeyUnreadable` absorbing and retry the secret load on the status poll or a tray action | `PermissionMissing` can leave `KeyUnreadable`; a fixed secret file needs a restart | Review round 10, D-L2 |
| Huddle | Clean up damaged secret aside files and keep a second same-second aside | Aside files are never removed; a second rename in the same second replaces the earlier aside | Review round 10, D-L3 (unverified) |
| Git history | Round 7 commit `3cf573d` has no body with its root cause | History lacks the reason | Review round 8, low 10 |
| Huddle | The desktop adapter parses `<huddle id>:<seq>` itself instead of through `HuddleId` | Two copies of one format; the proof crate never ran the real parser | Review e6-fix, M |
| Huddle | An old-format cursor no longer parses, so a huddle open across the upgrade starts a new call | One huddle splits into two calls; the old one ends by idle after 5 min; no line lost | Review e6-fix, M |
| Huddle | The resume reads the whole outbox: no index on `(source, stream_key)`, sent rows never deleted | Resume slows as the outbox grows | Review e6-fix, L |
| Outbox | `ON CONFLICT DO NOTHING` still drops a new line silently when the outbox is unreadable at resume or a late Meet event reuses a pruned session's seq | The line is lost with no error | Review e6-fix, M |
| Huddle | Find why the caption reader goes silent after an app restart, then fix it. Run one silent E6 restart with `lifefs_huddle_captions=debug` and read `huddle.list_matches_cache` and `huddle.busy_reads` | After a restart Slack's caption list can stop changing while the app reports healthy, so the rest of the huddle is not recorded. E6 is not proven after a restart | E6 final run, review e6-fix H |
| Huddle | The busy-read limit takes 20 s, not the stated 10 s, and health is never judged when all of Slack answers busy. Set `is_list_answering` to `busy_reads == 0` and let the settle timer do the timing | A fully busy Slack window can stay healthy and silent | Review e6-fix, section 18 |
