//! The desktop's Stop and Resume of a session, relayed to the extension. The desktop writes each
//! request into the outbox; the host sends it once per port and keeps it there until the worker
//! confirms its id, so a frame lost with the port, or a worker that ended before it stored the
//! request, gets it again from the next host. The worker applies each id once. A Resume drops
//! the session's stop requests, and a Resume is sent only while no newer stop waits, so the
//! worker hears the newest wish last.

use std::collections::HashMap;
use std::io::Write;

use lifefs_outbox::{Outbox, ResumeRequest, StopRequest};

use crate::message::HostMessage;
use crate::serve::{HostError, send};

/// The requests this host last sent for each session, kept until the worker confirms their id.
/// A request that is not here, or differs (the user pressed Stop or Resume again), is sent at
/// the next relay. A new host starts empty, so it sends every request the worker never confirmed.
#[derive(Default)]
pub struct InFlight {
    stops: HashMap<String, StopRequest>,
    resumes: HashMap<String, ResumeRequest>,
}

impl InFlight {
    /// Sends each stop and resume request of a session in `held` that this host has not sent.
    pub fn relay<W: Write>(
        &mut self,
        to_extension: &mut W,
        outbox: &Outbox,
        held: &[String],
    ) -> Result<(), HostError> {
        for request in outbox.stop_requests_for(held)? {
            if self.stops.get(&request.session_id) == Some(&request) {
                continue;
            }
            let stop = HostMessage::StopSession {
                session_id: request.session_id.clone(),
                request_id: request.request_id(),
            };
            send(to_extension, &stop)?;
            self.stops.insert(request.session_id.clone(), request);
        }
        for request in outbox.resume_requests_for(held)? {
            if self.resumes.get(&request.session_id) == Some(&request) {
                continue;
            }
            let resume = HostMessage::ResumeSession {
                session_id: request.session_id.clone(),
                request_id: request.request_id,
            };
            send(to_extension, &resume)?;
            // The Resume dropped the session's stop requests, so no confirm of them is due.
            self.stops.remove(&request.session_id);
            self.resumes.insert(request.session_id.clone(), request);
        }
        Ok(())
    }

    /// The worker stored the stop `request_id`. The request in flight is done when it is that
    /// one; a confirmation of an older id leaves a newer Stop in flight.
    pub fn confirm_stop(
        &mut self,
        outbox: &Outbox,
        session_id: &str,
        request_id: i64,
    ) -> Result<(), HostError> {
        let is_in_flight = self
            .stops
            .get(session_id)
            .is_some_and(|request| request.request_id() == request_id);
        if is_in_flight && let Some(request) = self.stops.remove(session_id) {
            outbox.forget_stop_request(&request)?;
        }
        Ok(())
    }

    /// The worker stored the resume `request_id`, as `confirm_stop` for a Resume.
    pub fn confirm_resume(
        &mut self,
        outbox: &Outbox,
        session_id: &str,
        request_id: i64,
    ) -> Result<(), HostError> {
        let is_in_flight = self
            .resumes
            .get(session_id)
            .is_some_and(|request| request.request_id == request_id);
        if is_in_flight && let Some(request) = self.resumes.remove(session_id) {
            outbox.forget_resume_request(&request)?;
        }
        Ok(())
    }
}
