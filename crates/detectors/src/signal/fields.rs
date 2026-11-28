//! One line's attributes, read by key into typed values.

use std::str::FromStr;

use capture_protocol::DeviceChangeCause;
use jiff::Timestamp;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use strum::VariantArray;

use super::{Access, LevelReading, LineError, PermissionReport, PermissionState, Rebuild, Stem};
use crate::line_names as names;

/// A heartbeat's length when its level line names none.
const HEARTBEAT_MS: u64 = 1000;

/// One line's attributes, read by key.
pub(super) struct Fields<'a> {
    pub(super) line: &'static str,
    pub(super) attributes: &'a Map<String, Value>,
}

impl<'a> Fields<'a> {
    fn value(&self, field: &str) -> Option<&'a Value> {
        self.attributes.get(field).filter(|value| !value.is_null())
    }

    fn wrong_type(&self, field: &'static str, expected: &'static str) -> LineError {
        LineError::WrongType {
            line: self.line,
            field,
            expected,
        }
    }

    pub(super) fn required<T>(
        &self,
        field: &'static str,
        value: Option<T>,
    ) -> Result<T, LineError> {
        value.ok_or(LineError::MissingField {
            line: self.line,
            field,
        })
    }

    pub(super) fn text(&self, field: &'static str) -> Result<Option<&'a str>, LineError> {
        self.value(field)
            .map(|value| {
                value
                    .as_str()
                    .ok_or_else(|| self.wrong_type(field, "a string"))
            })
            .transpose()
    }

    pub(super) fn flag(&self, field: &'static str) -> Result<Option<bool>, LineError> {
        self.value(field)
            .map(|value| {
                value
                    .as_bool()
                    .ok_or_else(|| self.wrong_type(field, "a boolean"))
            })
            .transpose()
    }

    pub(super) fn required_flag(&self, field: &'static str) -> Result<bool, LineError> {
        self.required(field, self.flag(field)?)
    }

    pub(super) fn count(&self, field: &'static str) -> Result<Option<u64>, LineError> {
        self.value(field)
            .map(|value| {
                value
                    .as_u64()
                    .ok_or_else(|| self.wrong_type(field, "a whole number, 0 or more"))
            })
            .transpose()
    }

    pub(super) fn number(&self, field: &'static str) -> Result<Option<f64>, LineError> {
        self.value(field)
            .map(|value| {
                value
                    .as_f64()
                    .ok_or_else(|| self.wrong_type(field, "a number"))
            })
            .transpose()
    }

    pub(super) fn time(&self, field: &'static str) -> Result<Option<Timestamp>, LineError> {
        self.text(field)?
            .map(|text| {
                text.parse()
                    .map_err(|_not_a_time| self.wrong_type(field, "an RFC 3339 time"))
            })
            .transpose()
    }

    /// A field that holds one code of a set this crate owns.
    pub(super) fn code<T>(&self, field: &'static str) -> Result<Option<T>, LineError>
    where
        T: FromStr + VariantArray + Copy + Into<&'static str>,
    {
        let Some(text) = self.text(field)? else {
            return Ok(None);
        };
        text.parse()
            .map(Some)
            .map_err(|_unknown| LineError::UnknownCode {
                line: self.line,
                field,
                found: text.to_owned(),
                options: T::VARIANTS
                    .iter()
                    .map(|option| Into::<&'static str>::into(*option))
                    .collect::<Vec<_>>()
                    .join(", "),
            })
    }

    /// A field that holds one code of a set another crate owns, read with that crate's serde
    /// impl so a renamed code is a compile error or a refused line, never a silent miss. The
    /// refusal lists the owner's codes as its serde impl writes them.
    pub(super) fn owned_code<T: DeserializeOwned + Serialize + VariantArray>(
        &self,
        field: &'static str,
    ) -> Result<Option<T>, LineError> {
        let Some(text) = self.text(field)? else {
            return Ok(None);
        };
        serde_json::from_value(Value::String(text.to_owned()))
            .map(Some)
            .map_err(|_refusal: serde_json::Error| LineError::UnknownCode {
                line: self.line,
                field,
                found: text.to_owned(),
                options: options_of::<T>(),
            })
    }

    pub(super) fn stem(&self) -> Result<Stem, LineError> {
        self.required(names::CAPTURE_STEM, self.owned_code(names::CAPTURE_STEM)?)
    }

    /// Why the stream moved. A line with no cause reads as a fault.
    pub(super) fn rebuild(&self) -> Result<Rebuild, LineError> {
        let cause = self.owned_code::<DeviceChangeCause>(names::AUDIO_CHANGE_CAUSE)?;
        Ok(match cause {
            Some(DeviceChangeCause::TapFormatChanged | DeviceChangeCause::TapRateMismatch) => {
                Rebuild::Routine
            }
            Some(
                DeviceChangeCause::MicPickChanged
                | DeviceChangeCause::MicLost
                | DeviceChangeCause::MicLidClosed
                | DeviceChangeCause::TapAggregateDied
                | DeviceChangeCause::TapStaleAfterRouteChange
                | DeviceChangeCause::TapStalled,
            )
            | None => Rebuild::Fault,
        })
    }

    pub(super) fn permission(&self) -> Result<PermissionReport, LineError> {
        let service = self.required(
            names::PERMISSION_SERVICE,
            self.owned_code(names::PERMISSION_SERVICE)?,
        )?;
        let state = self.required(
            names::PERMISSION_STATE,
            self.owned_code::<PermissionState>(names::PERMISSION_STATE)?,
        )?;
        let access = match state {
            PermissionState::Denied | PermissionState::Restricted => Access::Refused,
            PermissionState::Granted
            | PermissionState::NotDetermined
            | PermissionState::Unknown => Access::NotRefused,
        };
        Ok(PermissionReport { service, access })
    }

    pub(super) fn level(&self) -> Result<LevelReading, LineError> {
        let interval_ms = self.count(names::DURATION_MS)?.unwrap_or(HEARTBEAT_MS);
        let covered_s = std::time::Duration::from_millis(interval_ms).as_secs_f64();
        let is_speaking = self.flag(names::MIC_IS_SPEAKING)? == Some(true);
        Ok(LevelReading {
            mic_peak_dbfs: self.number(names::MIC_PEAK_DBFS)?,
            remote_peak_dbfs: self.number(names::REMOTE_PEAK_DBFS)?,
            speech_s: if is_speaking { covered_s } else { 0.0 },
        })
    }
}

/// The codes of `T`, as its serde impl writes them.
fn options_of<T: Serialize + VariantArray>() -> String {
    T::VARIANTS
        .iter()
        .filter_map(|variant| match serde_json::to_value(variant) {
            Ok(Value::String(code)) => Some(code),
            Ok(_) | Err(_) => None,
        })
        .collect::<Vec<_>>()
        .join(", ")
}
