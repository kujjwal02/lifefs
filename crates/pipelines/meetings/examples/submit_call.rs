//! Live-test driver until intake lands: writes a synthetic Meet call as observations in the
//! extension's wire shape, records a meeting for it, and submits the observation set as the
//! meeting's input, which queues the transcribe job. Prints the meeting id.
//!
//! `cargo run -p lifefs-meetings --example submit_call -- --captions 14`

use std::io::Write as _;

use anyhow::Context as _;
use clap::Parser;
use jiff::{SignedDuration, Timestamp};
use lifefs_core::{InputRevision, ObservationId, PipelineVersion, SourceKind};
use lifefs_store::{NewMeeting, NewObservation, ObservationWrite, Resubmit, Store};
use serde_json::{Value, json};

#[derive(Parser)]
struct Args {
    /// Caption lines to send, at most 14. Under 3 makes a call too short for a note.
    #[arg(long, default_value_t = 14)]
    captions: usize,
    /// Add one stored body the Meet parser cannot read, among the caption lines.
    #[arg(long)]
    unreadable_body: bool,
}

const SCRIPT: [(&str, &str); 14] = [
    (
        "Asha",
        "Morning Ben, shall we go through the launch checklist for the billing page?",
    ),
    (
        "Ben",
        "Yes. The payment form passed review yesterday, so that part is done.",
    ),
    (
        "Asha",
        "Good. What about the invoice emails, are the templates final?",
    ),
    (
        "Ben",
        "Not yet. Legal wants the refund wording changed before we ship them.",
    ),
    (
        "Asha",
        "Then let's hold the invoice emails and launch the page without them.",
    ),
    (
        "Ben",
        "Agreed, we launch the billing page on Thursday without the invoice emails.",
    ),
    (
        "Asha",
        "I will send legal the new refund wording by Wednesday noon.",
    ),
    (
        "Ben",
        "I can update the templates once legal signs off on that wording.",
    ),
    (
        "Asha",
        "One open point is whether we need a German translation for launch.",
    ),
    (
        "Ben",
        "I am not sure, the sales team never told us about German customers.",
    ),
    (
        "Asha",
        "Let's ask sales and decide next week, it should not block Thursday.",
    ),
    (
        "Ben",
        "Fine. I will also add monitoring on the payment form errors before launch.",
    ),
    (
        "Asha",
        "Great, that covers it. Thanks Ben, talk on Thursday.",
    ),
    ("Ben", "Thanks Asha, see you then."),
];

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let database_url = std::env::var("DATABASE_URL").context("DATABASE_URL is not set")?;
    let store = Store::connect(&database_url).await?;
    store.migrate().await?;
    let started_at = Timestamp::now() - SignedDuration::from_mins(20);
    let session = format!(
        "live-{}-{}",
        Timestamp::now().as_nanosecond(),
        args.captions
    );
    let mut bodies = call_bodies(started_at, args.captions.min(SCRIPT.len()))?;
    if args.unreadable_body {
        bodies.insert(5, unreadable_body(started_at));
    }
    let mut ids: Vec<ObservationId> = Vec::with_capacity(bodies.len());
    for (offset_s, body) in bodies {
        let seq = body.get("seq").and_then(Value::as_u64).context("seq")?;
        let written = store
            .put_observation(&NewObservation {
                source_kind: SourceKind::Meet,
                external_id: format!("{session}:{seq}"),
                stream_key: session.clone(),
                observed_at: started_at + SignedDuration::from_secs(offset_s),
                raw: serde_json::to_vec(&body)?,
            })
            .await?;
        ids.push(match written {
            ObservationWrite::Inserted(id)
            | ObservationWrite::Unchanged(id)
            | ObservationWrite::Conflict(id) => id,
        });
    }
    let meeting = store
        .add_meeting(&NewMeeting {
            source_kind: SourceKind::Meet,
            stream_key: session,
            title: Some("Billing launch sync".to_owned()),
            started_at,
            input_revision: InputRevision::FIRST,
            pipeline_version: PipelineVersion::parse(env!("CARGO_PKG_VERSION"))?,
        })
        .await?;
    let meeting = match meeting {
        lifefs_store::Recorded::Inserted(id) | lifefs_store::Recorded::Existing(id) => id,
    };
    let submission = store
        .submit_input(meeting, &ids, Resubmit::WhenChanged)
        .await?;
    writeln!(
        std::io::stdout().lock(),
        "meeting {meeting} observations {} submission {submission:?}",
        ids.len()
    )?;
    Ok(())
}

/// The extension's lines for one call: start, roster, health, captions, end. Each with its
/// offset in seconds from the start.
fn call_bodies(started_at: Timestamp, captions: usize) -> anyhow::Result<Vec<(i64, Value)>> {
    let at = |offset_s: i64| (started_at + SignedDuration::from_secs(offset_s)).to_string();
    let mut bodies = vec![
        (
            0,
            json!({"seq":1,"received_at":at(0),"event":{"kind":"call_started","at":at(0),
            "platform":"meet","meeting_code":"abc-defg-hij","title":"Billing launch sync",
            "tab_id":7}}),
        ),
        (
            1,
            json!({"seq":2,"received_at":at(1),"event":{"kind":"roster","at":at(1),
            "participants":[{"device_id":"d1","name":"Asha","is_self":true},
                            {"device_id":"d2","name":"Ben","is_self":false}]}}),
        ),
        (
            2,
            json!({"seq":3,"received_at":at(2),"event":{"kind":"health","at":at(2),
            "source":"channel","captions_on":true,"parse_failures":0}}),
        ),
    ];
    let mut offset_s = 5;
    for (index, (speaker, text)) in SCRIPT.iter().take(captions).enumerate() {
        let seq = 4 + u64::try_from(index)?;
        let device = if *speaker == "Asha" { "d1" } else { "d2" };
        bodies.push((
            offset_s,
            json!({"seq":seq,"received_at":at(offset_s),"event":{"kind":"caption","at":at(offset_s),
                "device_id":device,"utterance_id":format!("u{index}"),"version":1,
                "speaker":speaker,"text":text,"source":"channel"}}),
        ));
        offset_s += 40;
    }
    let seq = 4 + u64::try_from(captions)?;
    bodies.push((
        offset_s,
        json!({"seq":seq,"received_at":at(offset_s),"event":{"kind":"call_ended","at":at(offset_s),
            "reason":"left"}}),
    ));
    Ok(bodies)
}

/// A caption with no `text`: the host stores such a line raw.
fn unreadable_body(started_at: Timestamp) -> (i64, Value) {
    let at = started_at.to_string();
    (
        30,
        json!({"seq":1000,"received_at":at,"event":{"kind":"caption","at":at,"device_id":"d1"}}),
    )
}
