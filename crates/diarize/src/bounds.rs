//! Bounds checks on model paths, audio and native output. The native library is not trusted.

use std::path::Path;

use sherpa_onnx::SpeakerEmbeddingExtractorConfig;

use crate::{DiarizeError, SAMPLE_RATE};

pub(crate) fn sample_ms(samples: usize) -> u64 {
    (samples as u64).saturating_mul(1000) / SAMPLE_RATE as u64
}

pub(crate) fn model_path(path: &Path) -> Result<String, DiarizeError> {
    let value = path.to_str().ok_or(DiarizeError::InvalidModelPath)?;
    if !path.is_absolute() || value.contains('\0') || value.len() > 4096 || !path.is_file() {
        return Err(DiarizeError::InvalidModelPath);
    }
    Ok(value.into())
}

pub(crate) fn embedding_config(
    path: &Path,
    threads: u8,
) -> Result<SpeakerEmbeddingExtractorConfig, DiarizeError> {
    Ok(SpeakerEmbeddingExtractorConfig {
        model: Some(model_path(path)?),
        num_threads: i32::from(threads),
        ..Default::default()
    })
}

pub(crate) fn validate_audio(samples: &[f32], maximum: usize) -> Result<(), DiarizeError> {
    if samples.len() > maximum {
        return Err(DiarizeError::AudioTooLong);
    }
    if samples
        .iter()
        .any(|sample| !sample.is_finite() || sample.abs() > 1.0)
    {
        return Err(DiarizeError::InvalidAudio);
    }
    Ok(())
}

pub(crate) fn normalize(vector: &mut [f32]) -> Result<(), DiarizeError> {
    if vector.is_empty() || vector.len() > 4096 || vector.iter().any(|v| !v.is_finite()) {
        return Err(DiarizeError::InvalidOutput);
    }
    let norm = vector
        .iter()
        .map(|&v| f64::from(v).powi(2))
        .sum::<f64>()
        .sqrt();
    if norm <= f64::EPSILON {
        return Err(DiarizeError::InvalidOutput);
    }
    #[allow(clippy::cast_possible_truncation)] // normalized components bounded to [-1,1]
    for value in vector {
        *value = (f64::from(*value) / norm) as f32;
    }
    Ok(())
}

pub(crate) fn milliseconds(seconds: f32, samples: usize) -> Result<u64, DiarizeError> {
    #[allow(clippy::cast_precision_loss)] // input is <= two hours
    let duration = samples as f64 / SAMPLE_RATE as f64;
    if !seconds.is_finite() || seconds < 0. || f64::from(seconds) > duration + 0.05 {
        return Err(DiarizeError::InvalidOutput);
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    // finite, bounded and nonnegative
    Ok((f64::from(seconds).min(duration) * 1000.).round() as u64)
}

pub(crate) fn sample_offset(ms: u64) -> Result<usize, DiarizeError> {
    usize::try_from(ms)
        .ok()
        .and_then(|v| v.checked_mul(SAMPLE_RATE / 1000))
        .ok_or(DiarizeError::InvalidOutput)
}
