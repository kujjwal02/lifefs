//! The capture rules: whether the mic, the call's sound, the audio helper and the window video
//! record. They read the supervisor's lines for the helpers' reports and the level lines.

mod audio_helper;
mod audio_run;
mod helper_run;
mod mic;
mod remote_audio;
mod stem_samples;
mod video;

pub(crate) use audio_helper::AudioHelper;
pub(crate) use mic::Mic;
pub(crate) use remote_audio::RemoteAudio;
pub(crate) use video::Video;
