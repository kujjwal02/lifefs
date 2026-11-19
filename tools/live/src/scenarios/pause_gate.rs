//! The pause gates (decision 54): a Meet caption, chat or roster line captured while Meet was
//! paused is refused, by the host and again by the server, however late it arrives; a line
//! captured before the pause is stored, and heartbeats are stored. The scenario runs the real
//! native host on a scratch outbox, uploads what the host stored the way the drainer does, and
//! counts what the server holds for the session.

use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use anyhow::Context as _;
use jiff::Timestamp;
use lifefs_core::SourceKind;
use lifefs_native_host::frames::{FrameFlow, read_frame, write_frame};
use lifefs_native_host::message::PROTOCOL_VERSION;
use lifefs_native_host::{HostError, serve};
use lifefs_outbox::{Outbox, ServerSync, SwitchedTo};
use reqwest::Method;
use serde_json::{Value, json};

use crate::live::Live;
use crate::narrate::say;
use crate::server::Timers;

pub const TIMERS: Timers = Timers::SHORT;
const UPLOAD_BATCH: usize = 100;

/// # Errors
/// The host, the outbox or the server failed. A refused or stored line that differs from the
/// rule is a failed check.
pub async fn run(live: &Live) -> anyhow::Result<()> {
    let data_dir = live.run_dir().join("host");
    std::fs::create_dir_all(&data_dir)?;
    let outbox = Arc::new(Outbox::open(&data_dir.join("outbox.sqlite"))?);
    let session = format!("live-gate-{}", Timestamp::now().as_second());

    let before = through_host(
        &outbox,
        &data_dir,
        &session,
        1,
        &[
            json!({"kind": "call_started", "at": now(), "platform": "meet", "meeting_code": "codegate", "title": "Gate"}),
            caption(),
        ],
    )
    .await?;
    say(format!("gate: before the pause {}", summary(&before)));
    live.check(
        "gate: before the pause every line is stored",
        before.iter().all(|reply| reply.kind == "ack"),
    );

    let paused_at = Timestamp::now();
    switch(live, &outbox, SwitchedTo::Paused, paused_at).await?;
    during_pause(live, &outbox, &data_dir, &session, paused_at).await?;

    let uploaded = upload(live, &outbox).await?;
    say(format!("gate: uploaded {uploaded} stored lines"));
    let stored = live
        .rows(
            "SELECT coalesce(body->'payload'->'event'->>'kind', body->'event'->>'kind', '?'), count(*)::text \
             FROM observations WHERE stream_key = $1 GROUP BY 1 ORDER BY 1",
            &[&session],
        )
        .await?;
    say(format!(
        "gate: server holds (kind count) {}",
        stored.join(", ")
    ));
    live.check(
        "gate: the server holds the pre-pause captions and the call start, and no other content",
        stored == ["call_started 1", "caption 2", "heartbeat 2"],
    );
    paused_start_has_no_title(live, &outbox, &data_dir, &session).await?;
    switch(live, &outbox, SwitchedTo::Recording, Timestamp::now()).await?;
    after_resume(live, &outbox, &data_dir, &session, paused_at).await?;
    Ok(())
}

/// Pauses or resumes Meet as the desktop does: the outbox's switch log first, then the server.
async fn switch(
    live: &Live,
    outbox: &Outbox,
    switched_to: SwitchedTo,
    at: Timestamp,
) -> anyhow::Result<()> {
    outbox.record_switch(SourceKind::Meet, switched_to, at, ServerSync::Told)?;
    let reply = match switched_to {
        SwitchedTo::Paused => {
            let body = json!({"at": at.to_string()});
            live.api(Method::POST, "/sources/meet/pause", Some(&body))
                .await?
        }
        SwitchedTo::Recording => live.api(Method::POST, "/sources/meet/resume", None).await?,
    };
    anyhow::ensure!(
        reply.status == 204,
        "the server answered {} to the switch",
        reply.status
    );
    Ok(())
}

/// After the resume, a caption captured during the pause is still refused by the host, and by
/// the server when a client skips the host; a caption captured now is stored.
async fn after_resume(
    live: &Live,
    outbox: &Arc<Outbox>,
    data_dir: &Path,
    first_session: &str,
    paused_at: Timestamp,
) -> anyhow::Result<()> {
    let session = format!("{first_session}-resumed");
    let in_pause = (paused_at + jiff::SignedDuration::from_millis(1)).to_string();
    let replies = through_host(
        outbox,
        data_dir,
        &session,
        1,
        &[caption_at(&in_pause, "u2"), caption_at(&now(), "u3")],
    )
    .await?;
    say(format!("gate: after the resume {}", summary(&replies)));
    live.check(
        "gate: after the resume the host refuses a line captured in the pause and stores a new one",
        matches!(
            replies.as_slice(),
            [late, fresh]
                if late.kind == "rejected" && late.reason == "paused" && fresh.kind == "ack"
        ),
    );
    upload(live, outbox).await?;
    // A client that skips the host: the server's own gate.
    let body = json!({"stream_key": session, "observed_at": in_pause,
        "payload": {"seq": 9, "received_at": now(), "event": caption_at(&in_pause, "u4")}});
    let reply = live
        .api(
            Method::PUT,
            &format!("/observations/meet/{session}:9"),
            Some(&body),
        )
        .await?;
    let outcome = reply.json()?.get("outcome").cloned().unwrap_or_default();
    say(format!(
        "gate: the server answered {} {outcome} to a paused line",
        reply.status
    ));
    live.check(
        "gate: the server withholds a caption captured in the pause",
        reply.status == 200 && outcome == "withheld_paused",
    );
    let stored = live
        .rows(
            "SELECT coalesce(body->'payload'->'event'->>'kind', body->'event'->>'kind', '?'), count(*)::text \
             FROM observations WHERE stream_key = $1 GROUP BY 1 ORDER BY 1",
            &[&session],
        )
        .await?;
    say(format!(
        "gate: after the resume the server holds {}",
        stored.join(", ")
    ));
    live.check(
        "gate: after the resume the server holds only the caption captured after it",
        stored == ["caption 1"],
    );
    Ok(())
}

/// A call that starts while paused is stored with no title, and its `titled` is refused until
/// capture records (decision 54). It checks that no title value is stored (the host writes
/// `null`), not what the title was, so it never reaches the scenario's output.
async fn paused_start_has_no_title(
    live: &Live,
    outbox: &Arc<Outbox>,
    data_dir: &Path,
    first_session: &str,
) -> anyhow::Result<()> {
    let session = format!("{first_session}-late");
    let replies = through_host(
        outbox,
        data_dir,
        &session,
        1,
        &[
            json!({"kind": "call_started", "at": now(), "platform": "meet", "meeting_code": "codelate", "title": "Late gate"}),
            json!({"kind": "titled", "at": now(), "title": "Late gate"}),
        ],
    )
    .await?;
    say(format!("gate: a start while paused {}", summary(&replies)));
    live.check(
        "gate: a start while paused is stored, its titled is refused as paused",
        matches!(
            replies.as_slice(),
            [start, titled]
                if start.kind == "ack"
                    && titled.kind == "rejected"
                    && titled.reason == "paused"
        ),
    );
    upload(live, outbox).await?;
    let stored = live
        .rows(
            "SELECT coalesce(body->'payload'->'event', body->'event')->>'kind', \
                    (coalesce(body->'payload'->'event', body->'event')->>'title' IS NOT NULL)::text \
             FROM observations WHERE stream_key = $1 ORDER BY 1",
            &[&session],
        )
        .await?;
    say(format!(
        "gate: stored for the start while paused (kind carries-a-title) {}",
        stored.join(", ")
    ));
    live.check(
        "gate: the stored call start carries no title and no titled line is stored",
        stored == ["call_started false"],
    );
    Ok(())
}

/// Content lines in a pause are refused, and heartbeats are stored.
async fn during_pause(
    live: &Live,
    outbox: &Arc<Outbox>,
    data_dir: &Path,
    session: &str,
    paused_at: Timestamp,
) -> anyhow::Result<()> {
    // Captured before the pause and delivered during it: it was said while recording.
    let before_pause = (paused_at - jiff::SignedDuration::from_secs(2)).to_string();
    let during = through_host(
        outbox,
        data_dir,
        session,
        3,
        &[
            caption_at(&before_pause, "u0"),
            caption(),
            json!({"kind": "roster", "at": now(), "participants": [{"device_id": "d1", "name": "Tester"}]}),
            json!({"kind": "chat", "at": now(), "message_id": "m1", "sender": "Tester", "text": "hello", "source": "dom"}),
            json!({"kind": "heartbeat", "at": now()}),
            json!({"kind": "heartbeat", "at": now()}),
        ],
    )
    .await?;
    say(format!("gate: during the pause {}", summary(&during)));
    let (earlier, during) = during.split_at(1);
    live.check(
        "gate: a caption captured before the pause and delivered during it is stored",
        earlier.iter().all(|reply| reply.kind == "ack"),
    );
    let (content, heartbeats) = during.split_at(3);
    live.check(
        "gate: caption, roster and chat are refused as paused",
        content
            .iter()
            .all(|reply| reply.kind == "rejected" && reply.reason == "paused"),
    );
    live.check(
        "gate: heartbeats are stored during the pause",
        heartbeats.iter().all(|reply| reply.kind == "ack"),
    );
    Ok(())
}

fn text_of<'a>(frame: &'a Value, field: &str) -> &'a str {
    frame.get(field).and_then(Value::as_str).unwrap_or_default()
}

fn now() -> String {
    Timestamp::now().to_string()
}

fn caption() -> Value {
    caption_at(&now(), "u1")
}

fn caption_at(at: &str, utterance_id: &str) -> Value {
    json!({"kind": "caption", "at": at, "device_id": "d1", "utterance_id": utterance_id,
           "version": 1, "speaker": "Tester", "text": "gate words", "source": "dom"})
}

/// A host reply to one event.
struct Reply {
    kind: String,
    reason: String,
}

fn summary(replies: &[Reply]) -> String {
    replies
        .iter()
        .map(|reply| {
            if reply.reason.is_empty() {
                reply.kind.clone()
            } else {
                format!("{} ({})", reply.kind, reply.reason)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Sends `events` to a host on `outbox` as one tab would, seq from `first_seq`, and returns its
/// answer to each. The host ends when its input does.
async fn through_host(
    outbox: &Arc<Outbox>,
    data_dir: &Path,
    session: &str,
    first_seq: u64,
    events: &[Value],
) -> anyhow::Result<Vec<Reply>> {
    let mut input = Vec::new();
    // The host stores events only from a port that said hello, as the extension's worker does.
    let hello =
        json!({"type": "hello", "protocol": PROTOCOL_VERSION, "extension_version": "live-kit"});
    write_frame(
        &mut input,
        FrameFlow::FromExtension,
        hello.to_string().as_bytes(),
    )?;
    for (seq, event) in (first_seq..).zip(events) {
        let frame = json!({"type": "event", "seq": seq, "session_id": session, "event": event});
        write_frame(
            &mut input,
            FrameFlow::FromExtension,
            frame.to_string().as_bytes(),
        )?;
    }
    let (outbox, data_dir) = (Arc::clone(outbox), data_dir.to_owned());
    let output = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, HostError> {
        let mut output = Vec::new();
        serve(Cursor::new(input), &mut output, &outbox, &data_dir)?;
        Ok(output)
    })
    .await
    .context("the host thread panicked")??;
    let mut replies = Vec::new();
    let mut reader = Cursor::new(output);
    while let Some(frame) = read_frame(&mut reader, FrameFlow::ToExtension)? {
        let frame: Value = serde_json::from_slice(&frame)?;
        let kind = text_of(&frame, "type");
        if kind == "ack" || kind == "rejected" {
            replies.push(Reply {
                kind: kind.to_owned(),
                reason: text_of(&frame, "reason").to_owned(),
            });
        }
    }
    anyhow::ensure!(
        replies.len() == events.len(),
        "the host answered {} of {} events",
        replies.len(),
        events.len()
    );
    Ok(replies)
}

/// Uploads every stored row to the server, as the desktop's drainer does.
async fn upload(live: &Live, outbox: &Outbox) -> anyhow::Result<usize> {
    let rows = outbox.claim_batch(UPLOAD_BATCH)?;
    for row in &rows {
        let payload: Value = serde_json::from_str(&row.upload.body)?;
        let body = json!({"stream_key": row.upload.stream_key,
                          "observed_at": row.upload.observed_at.to_string(), "payload": payload});
        let path = format!("/observations/meet/{}", row.upload.external_id);
        let reply = live.api(Method::PUT, &path, Some(&body)).await?;
        anyhow::ensure!(
            reply.status / 100 == 2,
            "PUT {} answered {}",
            row.upload.external_id,
            reply.status
        );
    }
    outbox.mark_sent(&rows.iter().map(|row| row.id).collect::<Vec<_>>())?;
    Ok(rows.len())
}
