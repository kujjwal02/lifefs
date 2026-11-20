//! A Chrome extension shortcut as Chrome stores it, parsed into a key and its modifiers. Lifted
//! from meeting-capture's `browser-shortcut` crate (0.14.0).

/// A shortcut ready to press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcut {
    pub(super) key: Key,
    pub(super) modifiers: Modifiers,
}

/// The held modifiers, one bit per `Modifier`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Modifiers(u8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Modifier {
    Control,
    Option,
    Shift,
    Command,
}

impl Modifier {
    pub(super) const ALL: [Self; 4] = [Self::Control, Self::Option, Self::Shift, Self::Command];

    const fn bit(self) -> u8 {
        match self {
            Self::Control => 1,
            Self::Option => 2,
            Self::Shift => 4,
            Self::Command => 8,
        }
    }
}

impl Modifiers {
    const fn hold(&mut self, modifier: Modifier) {
        self.0 |= modifier.bit();
    }

    pub(super) const fn is_held(self, modifier: Modifier) -> bool {
        self.0 & modifier.bit() != 0
    }
}

/// The keys Chrome allows in a `commands` shortcut. Letters, digits and punctuation are the
/// characters they type, so the sender finds them on the current layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Key {
    Letter(u8),
    Digit(u8),
    Comma,
    Period,
    Space,
    Home,
    End,
    PageUp,
    PageDown,
    ForwardDelete,
    Up,
    Down,
    Left,
    Right,
}

/// Why a shortcut cannot be pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutError {
    UnknownKey,
    UnknownModifier,
    /// Chrome needs Ctrl, Alt or Command in a shortcut, so a bare key is not one it took.
    NoModifier,
}

impl Shortcut {
    /// Reads Chrome's accelerator text, such as `Command+Shift+U`. Chrome's Mac wording calls
    /// Command `Command` or `Ctrl`, and Control `MacCtrl`.
    ///
    /// # Errors
    ///
    /// A modifier or key Chrome does not name, or a shortcut with no modifier.
    pub fn from_chrome(text: &str) -> Result<Self, ShortcutError> {
        let mut parts: Vec<&str> = text.trim().split('+').map(str::trim).collect();
        // "Ctrl++" would name the plus key, which Chrome does not allow; it ends empty here.
        let key_text = parts.pop().unwrap_or_default();
        let mut modifiers = Modifiers::default();
        for part in parts {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "command" | "cmd" => modifiers.hold(Modifier::Command),
                "macctrl" | "control" => modifiers.hold(Modifier::Control),
                "alt" | "option" => modifiers.hold(Modifier::Option),
                "shift" => modifiers.hold(Modifier::Shift),
                _ => return Err(ShortcutError::UnknownModifier),
            }
        }
        if modifiers == Modifiers::default() {
            return Err(ShortcutError::NoModifier);
        }
        let key = Key::from_name(key_text).ok_or(ShortcutError::UnknownKey)?;
        Ok(Self { key, modifiers })
    }

    /// Holds Command or Control. On the Mac such a press inserts no text, so a press that lands
    /// in a window where the command is not bound, such as another Chrome profile, types nothing.
    /// Option and Shift alone type characters: Option+Shift+V types "◊".
    #[must_use]
    pub const fn is_text_free(self) -> bool {
        self.modifiers.is_held(Modifier::Command) || self.modifiers.is_held(Modifier::Control)
    }
}

impl Key {
    /// Chrome's key names.
    fn from_name(name: &str) -> Option<Self> {
        if let [byte] = name.as_bytes() {
            if byte.is_ascii_alphabetic() {
                return Some(Self::Letter(byte.to_ascii_uppercase()));
            }
            if byte.is_ascii_digit() {
                return Some(Self::Digit(*byte));
            }
        }
        let key = match name.to_ascii_lowercase().as_str() {
            "," | "comma" => Self::Comma,
            "." | "period" => Self::Period,
            "space" => Self::Space,
            "home" => Self::Home,
            "end" => Self::End,
            "pageup" => Self::PageUp,
            "pagedown" => Self::PageDown,
            "delete" => Self::ForwardDelete,
            "up" => Self::Up,
            "down" => Self::Down,
            "left" => Self::Left,
            "right" => Self::Right,
            _ => return None,
        };
        Some(key)
    }
}
