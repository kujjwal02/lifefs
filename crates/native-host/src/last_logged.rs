//! The memory of a line that goes out only when its value changes.

/// What the last line of one kind said, so a line goes out only when the value changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LastLogged<T> {
    Never,
    Said(T),
}

impl<T: Copy + PartialEq> LastLogged<T> {
    /// Whether `value` differs from the last line, and then remembers it.
    pub(crate) fn changes_to(&mut self, value: T) -> bool {
        if *self == Self::Said(value) {
            return false;
        }
        *self = Self::Said(value);
        true
    }
}
