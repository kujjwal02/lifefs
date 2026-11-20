/// Model, stem and inference failures. No variant carries file contents, paths or vectors.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DiarizeError {
    /// The path is not an existing absolute UTF-8 file, or it contains a NUL.
    #[error("Choose an existing local model file.")]
    InvalidModelPath,
    /// The native library could not load the model.
    #[error("The local speaker model could not be loaded.")]
    ModelLoad,
    /// The thread count or a speaker turn is outside its bound.
    #[error("Speaker inference options are invalid.")]
    InvalidOptions,
    /// The stem file could not be opened or decoded as WAV.
    #[error("The audio stem could not be read.")]
    StemUnreadable,
    /// The stem is not 16 kHz mono 16-bit PCM.
    #[error("The audio stem must be 16 kHz mono 16-bit PCM.")]
    StemFormat,
    /// The waveform has non-finite samples or values outside [-1, 1].
    #[error("Audio must be finite mono samples in the range -1 to 1.")]
    InvalidAudio,
    /// The waveform is longer than the duration limit.
    #[error("Audio exceeds the speaker inference duration limit.")]
    AudioTooLong,
    /// The clip is too short or silent.
    #[error("The clip does not contain enough clean speech for a voice embedding.")]
    InsufficientSpeech,
    /// The native call returned nothing.
    #[error("The local speaker model could not process this audio.")]
    Inference,
    /// The native output breaks a bound, so none of it is trusted.
    #[error("The local speaker model returned an invalid result.")]
    InvalidOutput,
    /// The segments of one call hold more than 256 speakers, past what a speaker number holds.
    #[error("The call holds more speakers than a speaker number can count.")]
    TooManySpeakers,
    /// An earlier inference panicked while it held the native models.
    #[error("The local speaker model is unusable after an earlier failure.")]
    EnginePoisoned,
}

/// One diarized interval, before it is narrowed to the core type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Turn {
    pub(crate) start_ms: u64,
    pub(crate) end_ms: u64,
    /// Zero-based index in first-appearance order.
    pub(crate) speaker: u32,
}

/// The voice centroid of one speaker. No `Debug`: the vector is biometric.
#[derive(Clone)]
pub(crate) struct DiarizedSpeaker {
    pub(crate) index: u32,
    /// Unit-norm centroid, or empty when the speaker has no clean turn of 1.5 s.
    pub(crate) embedding: Vec<f32>,
}

/// Checked native output.
#[derive(Default, Clone)]
pub(crate) struct Diarization {
    /// Turns in time order. Overlap between speakers is kept.
    pub(crate) turns: Vec<Turn>,
    /// Speakers in first-appearance order.
    pub(crate) speakers: Vec<DiarizedSpeaker>,
}
