//! Closed sets of stored strings. Each enum derives its conversions from strum and its serde and
//! schema names from serde, with the same `rename_all` case on both, so the stored text and the
//! wire text come from one variant name. [`ClosedSet`] adds the field name that parse errors
//! report.

pub use strum::VariantArray;

/// A text value outside a closed set. Names the field and every valid option.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{field} is {found:?}; valid options: {}", expected.join(", "))]
pub struct UnknownVariant {
    pub field: &'static str,
    pub found: String,
    pub expected: Vec<&'static str>,
}

impl UnknownVariant {
    /// The error for `found` outside `T`. Strum's `EnumString` calls it through
    /// `#[strum(parse_err_fn = UnknownVariant::of::<Self>)]`.
    #[must_use]
    pub fn of<T: ClosedSet>(found: &str) -> Self {
        Self {
            field: T::FIELD,
            found: found.to_owned(),
            expected: T::VARIANTS.iter().map(|variant| variant.as_str()).collect(),
        }
    }
}

/// A fieldless enum whose variants each carry one stored string.
pub trait ClosedSet: Copy + VariantArray + Into<&'static str> + 'static {
    /// Names the value in [`UnknownVariant`] errors.
    const FIELD: &'static str;

    /// The stored and wire name.
    #[must_use]
    fn as_str(self) -> &'static str {
        self.into()
    }
}
