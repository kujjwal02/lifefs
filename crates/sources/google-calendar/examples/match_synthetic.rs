//! Runs the calendar match over synthetic stored events, one scenario per tie-break, and prints
//! the winner and its rank parts. Every event and account here is made up.

use std::io::Write as _;

use jiff::Timestamp;
use lifefs_core::{ObservationId, Platform};
use lifefs_source_google_calendar::{
    CalendarMatch, CallWindow, MeetCode, latest_events, match_call,
};
use serde_json::{Value, json};

const WORK: &str = "work@example.com";
const HOME: &str = "home@example.com";

struct Scenario {
    name: &'static str,
    call: CallWindow,
    bodies: Vec<Value>,
    expected: &'static str,
}

fn main() -> anyhow::Result<()> {
    let accounts = vec![WORK.to_owned(), HOME.to_owned()];
    let mut out = std::io::stdout().lock();
    let mut failures = 0;
    for scenario in scenarios()? {
        let ids: Vec<ObservationId> = scenario
            .bodies
            .iter()
            .map(|_| ObservationId::mint())
            .collect();
        let (events, unreadable) = latest_events(ids.iter().copied().zip(scenario.bodies.iter()));
        let outcome = match match_call(&scenario.call, &events, &accounts) {
            CalendarMatch::Matched(matched) => format!(
                "{} (same code {}, overlap {} s, link {}, account {}; {} candidates)",
                matched.event_id,
                matched.rank.is_same_meet_code,
                matched.rank.overlap_s,
                matched.rank.has_meet_link,
                matched.rank.account_rank,
                matched.candidate_count,
            ),
            CalendarMatch::Unmatched(reason) => format!("no match: {reason:?}"),
        };
        let is_expected = outcome.starts_with(scenario.expected);
        if !is_expected {
            failures += 1;
        }
        writeln!(
            out,
            "{} {:<34} -> {outcome} [unreadable {unreadable}]",
            if is_expected { "ok  " } else { "FAIL" },
            scenario.name,
        )?;
    }
    writeln!(out, "{failures} failed")?;
    if failures > 0 {
        anyhow::bail!("{failures} scenarios picked another event");
    }
    Ok(())
}

fn scenarios() -> anyhow::Result<Vec<Scenario>> {
    let meet_call = |code: &str| -> anyhow::Result<CallWindow> {
        Ok(CallWindow {
            platform: Platform::Meet,
            started_at: at("10:00")?,
            ended_at: at("10:40")?,
            meet_code: MeetCode::from_link(&format!("https://meet.google.com/{code}")),
        })
    };
    let mut scenarios = vec![
        Scenario {
            name: "Meet code beats a longer overlap",
            call: meet_call("abc-defg-hij")?,
            bodies: vec![
                event(WORK, "long", "09:30", "10:30", Some("zzz-zzzz-zzz"), "1")?,
                event(
                    WORK,
                    "same-code",
                    "10:30",
                    "11:00",
                    Some("abc-defg-hij"),
                    "1",
                )?,
            ],
            expected: "same-code",
        },
        Scenario {
            name: "overlap beats a Meet link",
            call: meet_call("abc-defg-hij")?,
            bodies: vec![
                event(
                    WORK,
                    "short-link",
                    "10:30",
                    "11:00",
                    Some("zzz-zzzz-zzz"),
                    "1",
                )?,
                event(WORK, "long-no-link", "10:00", "10:40", None, "1")?,
            ],
            expected: "long-no-link",
        },
        Scenario {
            name: "Meet link breaks an equal overlap",
            call: meet_call("abc-defg-hij")?,
            bodies: vec![
                event(WORK, "no-link", "10:00", "10:40", None, "1")?,
                event(WORK, "link", "10:00", "10:40", Some("zzz-zzzz-zzz"), "1")?,
            ],
            expected: "link",
        },
    ];
    scenarios.extend(more_scenarios(meet_call)?);
    Ok(scenarios)
}

fn more_scenarios(
    meet_call: impl Fn(&str) -> anyhow::Result<CallWindow>,
) -> anyhow::Result<Vec<Scenario>> {
    Ok(vec![
        Scenario {
            name: "first account breaks a full tie",
            call: meet_call("abc-defg-hij")?,
            bodies: vec![
                event(HOME, "home-copy", "10:00", "10:40", None, "1")?,
                event(WORK, "work-copy", "10:00", "10:40", None, "1")?,
            ],
            expected: "work-copy",
        },
        Scenario {
            name: "a huddle never matches",
            call: CallWindow {
                platform: Platform::Slack,
                ..meet_call("abc-defg-hij")?
            },
            bodies: vec![event(WORK, "standup", "10:00", "10:40", None, "1")?],
            expected: "no match: Huddle",
        },
        Scenario {
            name: "the latest version wins",
            call: meet_call("abc-defg-hij")?,
            bodies: vec![
                event(WORK, "moved", "10:00", "10:40", None, "1")?,
                event(WORK, "moved", "15:00", "15:30", None, "2")?,
                event(WORK, "kept", "10:20", "10:30", None, "1")?,
            ],
            expected: "kept",
        },
        Scenario {
            name: "cancelled and all-day are skipped",
            call: meet_call("abc-defg-hij")?,
            bodies: vec![cancelled(WORK, "standup")?, all_day(WORK, "offsite")],
            expected: "no match: NoOverlappingEvent",
        },
    ])
}

fn at(time: &str) -> anyhow::Result<Timestamp> {
    Ok(format!("2026-11-19T{time}:00Z").parse()?)
}

fn event(
    account: &str,
    id: &str,
    start: &str,
    end: &str,
    meet_code: Option<&str>,
    version: &str,
) -> anyhow::Result<Value> {
    let mut event = json!({
        "id": id,
        "updated": format!("2026-11-18T0{version}:00:00Z"),
        "status": "confirmed",
        "summary": format!("  Synthetic   {id} "),
        "start": { "dateTime": at(start)?.to_string() },
        "end": { "dateTime": at(end)?.to_string() },
        "attendees": [
            { "email": account, "self": true, "responseStatus": "accepted" },
            { "email": "room@example.com", "resource": true },
        ],
    });
    if let (Some(code), Some(fields)) = (meet_code, event.as_object_mut()) {
        fields.insert(
            "hangoutLink".to_owned(),
            json!(format!("https://meet.google.com/{code}")),
        );
    }
    Ok(json!({ "account": account, "event": event }))
}

fn cancelled(account: &str, id: &str) -> anyhow::Result<Value> {
    let mut body = event(account, id, "10:00", "10:40", None, "3")?;
    if let Some(event) = body.get_mut("event").and_then(Value::as_object_mut) {
        event.insert("status".to_owned(), json!("cancelled"));
    }
    Ok(body)
}

fn all_day(account: &str, id: &str) -> Value {
    json!({
        "account": account,
        "event": {
            "id": id,
            "updated": "2026-11-18T01:00:00Z",
            "start": { "date": "2026-11-19" },
            "end": { "date": "2026-11-20" },
        },
    })
}
