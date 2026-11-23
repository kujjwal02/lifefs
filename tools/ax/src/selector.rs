//! Where a walk starts and what it looks for.

/// The element a walk starts from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Root {
    MainWindow,
    FocusedWindow,
    /// Every window of the app, in the app's order.
    AnyWindow,
    /// The app's menu bar extras: its status items and their open menus.
    MenuExtras,
    /// The first window whose title starts with the text.
    WindowTitle(String),
}

impl Root {
    /// # Errors
    /// The text names no root; the error lists the valid ones.
    pub fn parse(text: &str) -> Result<Self, String> {
        match text {
            "main-window" => Ok(Self::MainWindow),
            "focused-window" => Ok(Self::FocusedWindow),
            "any-window" => Ok(Self::AnyWindow),
            "menu-extras" => Ok(Self::MenuExtras),
            other => other
                .strip_prefix("title:")
                .filter(|prefix| !prefix.is_empty())
                .map(|prefix| Self::WindowTitle(prefix.to_owned()))
                .ok_or_else(|| {
                    format!(
                        "--root must be main-window, focused-window, any-window, menu-extras or \
                         title:<prefix>, got '{other}'"
                    )
                }),
        }
    }
}

/// Which text attribute a match reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextField {
    DomId,
    Description,
    Title,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextRule {
    Exact,
    Prefix,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextMatch {
    pub field: TextField,
    pub rule: TextRule,
    pub text: String,
}

impl TextMatch {
    fn new(field: TextField, rule: TextRule, text: String) -> Self {
        Self { field, rule, text }
    }
    pub fn dom_id_exact(text: String) -> Self {
        Self::new(TextField::DomId, TextRule::Exact, text)
    }
    pub fn dom_id_prefix(text: String) -> Self {
        Self::new(TextField::DomId, TextRule::Prefix, text)
    }
    pub fn description_exact(text: String) -> Self {
        Self::new(TextField::Description, TextRule::Exact, text)
    }
    pub fn description_prefix(text: String) -> Self {
        Self::new(TextField::Description, TextRule::Prefix, text)
    }
    pub fn title_exact(text: String) -> Self {
        Self::new(TextField::Title, TextRule::Exact, text)
    }
    pub fn title_prefix(text: String) -> Self {
        Self::new(TextField::Title, TextRule::Prefix, text)
    }

    #[must_use]
    pub fn holds(&self, found: Option<&str>) -> bool {
        found.is_some_and(|found| match self.rule {
            TextRule::Exact => found == self.text,
            TextRule::Prefix => found.starts_with(&self.text),
        })
    }
}

/// A control the walk looks for: every part given must hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selector {
    pub role: Option<String>,
    pub text: Option<TextMatch>,
}
