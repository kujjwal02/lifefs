//! One Meet tab session as the extension sends it to the server. Every line is made up.

use jiff::Timestamp;
use reqwest::Method;
use serde_json::{Value, json};

use crate::live::Live;
use crate::narrate::say;

pub struct MeetSession {
    pub key: String,
    code: String,
    seq: u64,
}

impl MeetSession {
    pub fn new(name: &str, stamp: i64, code: Option<&str>) -> Self {
        Self {
            key: format!("live-{name}-{stamp}"),
            code: code.map_or_else(|| format!("code{name}{stamp}"), str::to_owned),
            seq: 0,
        }
    }

    /// `call_started`, then three captions.
    pub async fn open(&mut self, live: &Live, label: &str) -> anyhow::Result<()> {
        self.start(live).await?;
        for _ in 0..3 {
            self.caption(live).await?;
        }
        say(format!(
            "{label}: lines sent, session {}",
            state_of(live, &self.key).await?
        ));
        Ok(())
    }

    /// `call_started` with its title, as a recording tab sends it.
    pub async fn start(&mut self, live: &Live) -> anyhow::Result<()> {
        let event = json!({"kind": "call_started", "at": now(), "platform": "meet",
                           "meeting_code": self.code, "title": "Drill call"});
        self.send(live, event).await
    }

    /// `call_started` alone, as the host stores it for a tab that joins while the source is
    /// paused: no title, since a title names people. The server withholds a titled start
    /// captured in a pause.
    pub async fn start_while_paused(&mut self, live: &Live) -> anyhow::Result<()> {
        let event = json!({"kind": "call_started", "at": now(), "platform": "meet",
                           "meeting_code": self.code, "title": null});
        self.send(live, event).await
    }

    /// `titled`, said at `at`.
    pub async fn titled(&mut self, live: &Live, at: Timestamp, title: &str) -> anyhow::Result<()> {
        let event = json!({"kind": "titled", "at": at.to_string(), "title": title});
        self.send(live, event).await
    }

    pub async fn caption(&mut self, live: &Live) -> anyhow::Result<()> {
        let event = json!({"kind": "caption", "at": now(), "device_id": "d1",
                           "utterance_id": (self.seq + 1).to_string(), "version": 1,
                           "speaker": "Tester", "text": format!("drill words {}", self.seq + 1),
                           "source": "dom"});
        self.send(live, event).await
    }

    /// `call_started` said at `at`, for a call whose lines carry their own past times.
    pub async fn start_at(&mut self, live: &Live, at: Timestamp) -> anyhow::Result<()> {
        let event = json!({"kind": "call_started", "at": at.to_string(), "platform": "meet",
                           "meeting_code": self.code, "title": "Drill call"});
        self.send(live, event).await
    }

    /// One caption line of `text`, said at `at`.
    pub async fn caption_at(
        &mut self,
        live: &Live,
        at: Timestamp,
        text: &str,
    ) -> anyhow::Result<()> {
        let event = json!({"kind": "caption", "at": at.to_string(), "device_id": "d1",
                           "utterance_id": (self.seq + 1).to_string(), "version": 1,
                           "speaker": "Tester", "text": text, "source": "dom"});
        self.send(live, event).await
    }

    pub async fn heartbeat_at(&mut self, live: &Live, at: Timestamp) -> anyhow::Result<()> {
        self.send(live, json!({"kind": "heartbeat", "at": at.to_string()}))
            .await
    }

    /// `call_ended` said at `at`.
    pub async fn end_at(&mut self, live: &Live, at: Timestamp, reason: &str) -> anyhow::Result<()> {
        self.send(
            live,
            json!({"kind": "call_ended", "at": at.to_string(), "reason": reason}),
        )
        .await
    }

    pub async fn heartbeat(&mut self, live: &Live) -> anyhow::Result<()> {
        self.send(live, json!({"kind": "heartbeat", "at": now()}))
            .await
    }

    /// `call_ended` with the extension's reason, such as `left` or `tab_closed`.
    pub async fn end(&mut self, live: &Live, reason: &str) -> anyhow::Result<()> {
        self.send(
            live,
            json!({"kind": "call_ended", "at": now(), "reason": reason}),
        )
        .await
    }

    async fn send(&mut self, live: &Live, event: Value) -> anyhow::Result<()> {
        self.seq += 1;
        let at = now();
        let body = json!({"stream_key": self.key, "observed_at": at,
                          "payload": {"seq": self.seq, "received_at": at, "event": event}});
        let reply = live
            .api(
                Method::PUT,
                &format!("/observations/meet/{}:{}", self.key, self.seq),
                Some(&body),
            )
            .await?;
        anyhow::ensure!(
            reply.status / 100 == 2,
            "PUT observation {} answered {}",
            self.seq,
            reply.status
        );
        Ok(())
    }
}

fn now() -> String {
    Timestamp::now().to_string()
}

/// The state of the session's call in `/calls/live`, `not live`, or `http <status>`.
///
/// The API's `session_id` is the stream key of the call's newest line, so it names whichever tab
/// spoke last, not every tab in the call. The lookup goes through the call the session joined.
pub async fn state_of(live: &Live, session: &str) -> anyhow::Result<String> {
    let call_ids = live
        .rows(
            "SELECT call_id::text FROM call_sessions WHERE source_kind = 'meet' AND stream_key = $1",
            &[session],
        )
        .await?;
    let Some(call_id) = call_ids.first() else {
        return Ok("not live".to_owned());
    };
    let reply = live.api(Method::GET, "/calls/live", None).await?;
    if reply.status != 200 {
        return Ok(format!("http {}", reply.status));
    }
    let calls = reply.json()?;
    let state = calls
        .as_array()
        .into_iter()
        .flatten()
        .find(|call| call.get("id").and_then(Value::as_str) == Some(call_id.as_str()))
        .and_then(|call| call.pointer("/status/state"))
        .and_then(Value::as_str)
        .unwrap_or("not live");
    Ok(state.to_owned())
}
