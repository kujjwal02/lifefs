//! Folds caption, chat and roster events into the transcript's lines and attendees.

use std::collections::BTreeMap;

use jiff::{SignedDuration, Timestamp};
use lifefs_core::{Attendee, ChatMessage, Segment};

use crate::event::{CallEvent, MeetLine, RosterParticipant};

pub(crate) struct Caption {
    device_id: String,
    version: u64,
    first_at: Timestamp,
    last_at: Timestamp,
    speaker: String,
    text: String,
}

struct Chat<'a> {
    device_id: Option<&'a str>,
    message: ChatMessage,
}

pub(crate) struct Collected {
    pub(crate) captions: Vec<Caption>,
    pub(crate) chat_messages: Vec<ChatMessage>,
    pub(crate) attendees: Vec<Attendee>,
}

pub(crate) fn collect(lines: &[MeetLine]) -> Collected {
    let mut collector = Collector::default();
    for line in lines {
        match &line.event {
            CallEvent::Caption {
                at,
                device_id,
                utterance_id,
                version,
                speaker,
                text,
                ..
            } => collector.add_caption(device_id, utterance_id, *at, *version, speaker, text),
            CallEvent::Chat {
                at,
                message_id,
                device_id,
                sender,
                text,
                ..
            } => collector.add_chat(message_id, device_id.as_deref(), *at, sender, text),
            CallEvent::Roster { participants, .. } => collector.add_roster(participants),
            // The app logs no caption or chat between a stop and a resume.
            CallEvent::CallStarted { .. }
            | CallEvent::Titled { .. }
            | CallEvent::Health { .. }
            | CallEvent::Heartbeat { .. }
            | CallEvent::RecordingStopped { .. }
            | CallEvent::RecordingResumed { .. }
            | CallEvent::CallEnded { .. }
            | CallEvent::Unknown => {}
        }
    }
    collector.finish()
}

#[derive(Default)]
struct Collector<'a> {
    captions: Vec<Caption>,
    caption_index: BTreeMap<(&'a str, &'a str), usize>,
    chats: Vec<Chat<'a>>,
    chat_ids: Vec<&'a str>,
    attendees: Vec<Attendee>,
}

impl<'a> Collector<'a> {
    fn add_caption(
        &mut self,
        device_id: &'a str,
        utterance_id: &'a str,
        at: Timestamp,
        version: u64,
        speaker: &str,
        text: &str,
    ) {
        let key = (device_id, utterance_id);
        let known = self
            .caption_index
            .get(&key)
            .and_then(|&index| self.captions.get_mut(index));
        if let Some(known) = known {
            known.first_at = known.first_at.min(at);
            known.last_at = known.last_at.max(at);
            if version >= known.version {
                known.version = version;
                speaker.clone_into(&mut known.speaker);
                text.clone_into(&mut known.text);
            }
        } else {
            self.caption_index.insert(key, self.captions.len());
            self.captions.push(Caption {
                device_id: device_id.to_owned(),
                version,
                first_at: at,
                last_at: at,
                speaker: speaker.to_owned(),
                text: text.to_owned(),
            });
        }
    }

    fn add_chat(
        &mut self,
        message_id: &'a str,
        device_id: Option<&'a str>,
        at: Timestamp,
        sender: &str,
        text: &str,
    ) {
        if self.chat_ids.contains(&message_id) {
            return;
        }
        self.chat_ids.push(message_id);
        self.chats.push(Chat {
            device_id,
            message: ChatMessage {
                sent_at: at,
                sender: sender.to_owned(),
                text: text.to_owned(),
            },
        });
    }

    fn add_roster(&mut self, participants: &[RosterParticipant]) {
        for participant in participants {
            let is_known = self
                .attendees
                .iter()
                .any(|known| known.platform_id.as_deref() == Some(participant.device_id.as_str()));
            if !is_known && !participant.name.trim().is_empty() {
                self.attendees.push(Attendee {
                    name: participant.name.trim().to_owned(),
                    is_self: participant.is_self,
                    platform_id: Some(participant.device_id.clone()),
                });
            }
        }
    }

    fn finish(self) -> Collected {
        let Self {
            mut captions,
            chats,
            attendees,
            ..
        } = self;
        let mut chat_messages = name_from_roster(&mut captions, chats, &attendees);
        captions.retain(|caption| !caption.text.trim().is_empty());
        captions.sort_by_key(|caption| caption.first_at);
        chat_messages.sort_by_key(|message| message.sent_at);
        Collected {
            captions,
            chat_messages,
            attendees,
        }
    }
}

// A caption or chat sent before the roster named its device has no name. It gets the device's
// attendee name, from any roster in the call: a late roster still names early lines, and the
// label matches the attendee list.
fn name_from_roster(
    captions: &mut [Caption],
    chats: Vec<Chat>,
    attendees: &[Attendee],
) -> Vec<ChatMessage> {
    let roster_name = |device_id: &str| {
        attendees
            .iter()
            .find(|attendee| attendee.platform_id.as_deref() == Some(device_id))
            .map(|attendee| attendee.name.clone())
    };
    for caption in captions {
        if caption.speaker.trim().is_empty()
            && let Some(name) = roster_name(&caption.device_id)
        {
            caption.speaker = name;
        }
    }
    chats
        .into_iter()
        .map(
            |Chat {
                 device_id,
                 mut message,
             }| {
                if message.sender.trim().is_empty()
                    && let Some(name) = device_id.and_then(roster_name)
                {
                    message.sender = name;
                }
                message
            },
        )
        .collect()
}

pub(crate) fn segments(captions: Vec<Caption>, started_at: Timestamp) -> Vec<Segment> {
    let offset_s = |at: Timestamp| {
        at.duration_since(started_at)
            .max(SignedDuration::ZERO)
            .as_secs_f64()
    };
    captions
        .into_iter()
        .map(|caption| {
            let start_s = offset_s(caption.first_at);
            Segment {
                start_s,
                end_s: offset_s(caption.last_at).max(start_s),
                speaker: caption.speaker,
                text: caption.text,
                speaker_number: None,
            }
        })
        .collect()
}

/// The label the local user's captions carry, else the roster name.
pub(crate) fn my_speaker(captions: &[Caption], attendees: &[Attendee]) -> Option<String> {
    let self_participant = attendees.iter().find(|attendee| attendee.is_self)?;
    let own_caption = captions
        .iter()
        .find(|caption| self_participant.platform_id.as_deref() == Some(&caption.device_id));
    Some(own_caption.map_or_else(
        || self_participant.name.clone(),
        |caption| caption.speaker.clone(),
    ))
}
