//! Speakers of a call: who spoke each line, whose voice it is, and the people the owner knows.
//!
//! A voice vector is written to `voiceprints` only by [`assign::assign_speaker`] with
//! [`assign::RememberVoice::Remember`]. No vector, name or transcript text reaches a log.

pub mod align;
pub mod assign;
mod assignment;
mod diarization;
pub mod error;
pub mod forget;
mod identify;
pub mod intake;
pub mod merge;
pub mod people;
pub mod speakers;
pub mod suggest;
pub mod voiceprint;

pub use diarization::naming_line_of;
pub use error::SpeakersError;
