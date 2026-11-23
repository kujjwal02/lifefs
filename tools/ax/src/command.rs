//! The command line. Every closed value is parsed here, once, with an error that names the
//! option and its valid values.

use clap::{Args, Parser, Subcommand};

use crate::selector::{Root, Selector, TextMatch};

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
    /// Whether an app with this bundle id runs: its pid and version.
    App {
        #[arg(long)]
        bundle_id: String,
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
        #[arg(long, default_value_t = 2_000)]
        timeout_ms: u64,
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
        #[arg(long)]
        timeout_ms: u64,
    },
}

/// The accessibility action `press` performs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Action {
    /// `AXPress`: a click.
    Press,
    /// `AXCancel`: closes an open menu.
    Cancel,
    /// `AXShowMenu`: opens a control's menu.
    ShowMenu,
}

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
    #[arg(long)]
    pub bundle_id: String,
    /// `main-window`, `focused-window`, `any-window`, `menu-extras`, or `title:<prefix>`.
    #[arg(long, value_parser = Root::parse, default_value = "main-window")]
    pub root: Root,
    /// The most elements one walk reads before it gives up.
    #[arg(long, default_value_t = 8_000)]
    pub max_nodes: usize,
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

impl Find {
    /// # Errors
    /// No option was given.
    pub fn selector(&self) -> Result<Selector, String> {
        let text = [
            (
                &self.dom_id,
                TextMatch::dom_id_exact as fn(String) -> TextMatch,
            ),
            (&self.dom_id_prefix, TextMatch::dom_id_prefix),
            (&self.description, TextMatch::description_exact),
            (&self.description_prefix, TextMatch::description_prefix),
            (&self.title, TextMatch::title_exact),
            (&self.title_prefix, TextMatch::title_prefix),
        ]
        .into_iter()
        .find_map(|(given, make)| given.clone().map(make));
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
