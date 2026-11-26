//! The command line. Every closed value is parsed here, once, with an error that names the
//! option and its valid values.

use clap::{Args, Parser, Subcommand};

use crate::selector::{AppTarget, Root};
#[cfg(target_os = "macos")]
use crate::selector::{Selector, TextField, TextMatch, TextRule};

#[derive(Debug, Parser)]
#[command(
    name = "lifefs-ax",
    about = "Find, read, wait for and press another app's controls"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Whether this process, or the terminal that started it, has the Accessibility permission.
    Trust,
    /// Whether the app runs: its pid and version.
    App {
        /// `bundle:<bundle id>` or `executable:<absolute path of its binary>`.
        #[arg(long, value_parser = AppTarget::parse)]
        app: AppTarget,
    },
    /// Every control under the root, one JSON object each, in walk order.
    List {
        #[command(flatten)]
        scope: Scope,
    },
    /// Waits for the control, then performs the action on it.
    Press {
        #[command(flatten)]
        scope: Scope,
        #[command(flatten)]
        find: Find,
        #[arg(long, value_enum, default_value_t = Action::Press)]
        action: Action,
    },
    /// The control's role, texts, value and whether it is enabled and selected.
    State {
        #[command(flatten)]
        scope: Scope,
        #[command(flatten)]
        find: Find,
    },
    /// Waits until the control shows, or with `--gone` until it no longer shows.
    Wait {
        #[command(flatten)]
        scope: Scope,
        #[command(flatten)]
        find: Find,
        #[arg(long)]
        gone: bool,
    },
}

/// What `press` does to the control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Action {
    /// `AXPress`: a click.
    Press,
    /// `AXCancel`: closes an open menu.
    Cancel,
    /// `AXShowMenu`: opens a control's menu.
    ShowMenu,
}

// The names serve the macOS walk only.
#[cfg(target_os = "macos")]
impl Action {
    #[must_use]
    pub const fn ax_name(self) -> &'static str {
        match self {
            Self::Press => "AXPress",
            Self::Cancel => "AXCancel",
            Self::ShowMenu => "AXShowMenu",
        }
    }
}

/// The app and where in it the walk starts.
#[derive(Debug, Args)]
pub struct Scope {
    /// `bundle:<bundle id>` or `executable:<absolute path of its binary>`.
    #[arg(long, value_parser = AppTarget::parse)]
    pub app: AppTarget,
    /// `main-window`, `focused-window`, `any-window`, `menu-extras`, or `title:<prefix>`.
    #[arg(long, value_parser = Root::parse, default_value = "main-window")]
    pub root: Root,
    /// The most elements one walk reads before it gives up.
    #[arg(long, default_value_t = 8_000)]
    pub max_nodes: usize,
    /// When the command stops reading the app and answers. A read in progress may run up to the
    /// 0.5 s messaging timeout past it.
    #[arg(long, default_value_t = 2_000)]
    pub timeout_ms: u64,
}

/// What the control matches. At least one option is needed; all given must hold.
#[derive(Debug, Args)]
pub struct Find {
    /// The accessibility role, such as `AXButton` or `AXMenuItem`.
    #[arg(long)]
    pub role: Option<String>,
    #[arg(long, group = "text")]
    pub dom_id: Option<String>,
    #[arg(long, group = "text")]
    pub dom_id_prefix: Option<String>,
    #[arg(long, group = "text")]
    pub description: Option<String>,
    #[arg(long, group = "text")]
    pub description_prefix: Option<String>,
    #[arg(long, group = "text")]
    pub title: Option<String>,
    #[arg(long, group = "text")]
    pub title_prefix: Option<String>,
}

#[cfg(target_os = "macos")]
impl Find {
    /// # Errors
    /// No option was given.
    pub fn selector(&self) -> Result<Selector, String> {
        let text = [
            (&self.dom_id, TextField::DomId, TextRule::Exact),
            (&self.dom_id_prefix, TextField::DomId, TextRule::Prefix),
            (&self.description, TextField::Description, TextRule::Exact),
            (
                &self.description_prefix,
                TextField::Description,
                TextRule::Prefix,
            ),
            (&self.title, TextField::Title, TextRule::Exact),
            (&self.title_prefix, TextField::Title, TextRule::Prefix),
        ]
        .into_iter()
        .find_map(|(given, field, rule)| given.clone().map(|text| TextMatch { field, rule, text }));
        if self.role.is_none() && text.is_none() {
            return Err(
                "give --role, or one of --dom-id, --dom-id-prefix, --description, \
                        --description-prefix, --title, --title-prefix"
                    .to_owned(),
            );
        }
        Ok(Selector {
            role: self.role.clone(),
            text,
        })
    }
}
