use serde::Serialize;

/// What a field's value is. The class decides where the value may be stored or sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldClass {
    /// Opaque identifier: ULID, hash, or a hashed name.
    Id,
    /// Value from a closed set, such as an error kind or a state name.
    Code,
    Count,
    DurationMs,
    Bytes,
    Version,
    Timestamp,
    /// Path with the home folder and personal names replaced.
    PathRedacted,
    /// Free text. Stays in local `debug/<scope>/text.jsonl`, never uploaded or kept in daily logs.
    Text,
}

impl FieldClass {
    /// Whether a value of this class may leave the device once upload exists.
    #[must_use]
    pub const fn is_shippable(self) -> bool {
        match self {
            Self::Id
            | Self::Code
            | Self::Count
            | Self::DurationMs
            | Self::Bytes
            | Self::Version
            | Self::Timestamp
            | Self::PathRedacted => true,
            Self::Text => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FieldSpec {
    pub key: &'static str,
    pub class: FieldClass,
    pub doc: &'static str,
}

const fn field(key: &'static str, class: FieldClass, doc: &'static str) -> FieldSpec {
    FieldSpec { key, class, doc }
}

/// Every log field key, sorted by key. Add a key here before a log line uses it.
// One field per line keeps the registry readable as a table.
#[rustfmt::skip]
static FIELDS: &[FieldSpec] = &[
    field("call.id", FieldClass::Id, "ULID made by the desktop at Call::Detected"),
    field("device.id", FieldClass::Id, "Device id from enrolment"),
    field("duration_ms", FieldClass::DurationMs, "Duration of the operation the line closes"),
    field("error.kind", FieldClass::Code, "Closed error kind of a failure"),
    field("job.attempt", FieldClass::Count, "Attempt number of a job, from 1"),
    field("job.id", FieldClass::Id, "Job row id"),
    field("job.kind", FieldClass::Code, "Job kind"),
    field("lifecycle.from", FieldClass::Code, "State before a transition"),
    field("lifecycle.name", FieldClass::Code, "Lifecycle enum name, such as call or job"),
    field("lifecycle.to", FieldClass::Code, "State after a transition"),
    field("meet.session.id", FieldClass::Id, "Extension session id per Meet tab"),
    field("meeting.id", FieldClass::Id, "Meeting id written to note frontmatter"),
    field("observation.id", FieldClass::Id, "Outbox and observation id"),
    field("service.instance.id", FieldClass::Id, "Process instance id, set at start"),
    field("service.version", FieldClass::Version, "Version of the running binary"),
    field("source.kind", FieldClass::Code, "SourceKind variant"),
];

/// The whole registry, sorted by key.
#[must_use]
pub fn fields() -> &'static [FieldSpec] {
    FIELDS
}

#[must_use]
pub fn lookup(key: &str) -> Option<&'static FieldSpec> {
    FIELDS
        .binary_search_by(|spec| spec.key.cmp(key))
        .ok()
        .and_then(|index| FIELDS.get(index))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCheck {
    Known(&'static FieldSpec),
    /// Dropped and counted in release builds.
    Unknown,
}

/// Look up a key at log time. Debug builds stop on an unknown key so it is fixed before release.
#[must_use]
pub fn check_key(key: &str) -> KeyCheck {
    let check = lookup(key).map_or(KeyCheck::Unknown, KeyCheck::Known);
    debug_assert!(
        check != KeyCheck::Unknown,
        "log field `{key}` is not in the telemetry registry"
    );
    check
}
