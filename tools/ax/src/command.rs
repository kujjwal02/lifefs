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

/// What `press` does to the control.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Action {
    /// `AXPress`: a click.
    Press,
    /// `AXCancel`: closes an open menu.
    Cancel,
    /// `AXShowMenu`: opens a control's menu.
    ShowMenu,
    /// A real left mouse click at the control's middle, for a control that ignores `AXPress`
    /// and opens on mouse events, such as the lifefs status item.
    Click,
}

/// The app and where in it the walk starts.
#[derive(Debug, Args)]
pub struct Scope {
    #[command(flatten)]
    pub app: AppTarget,
    /// `main-window`, `focused-window`, `any-window`, `menu-extras`, or `title:<prefix>`.
    #[arg(long, value_parser = Root::parse, default_value = "main-window")]
    pub root: Root,
    /// The most elements one walk reads before it gives up.
    #[arg(long, default_value_t = 8_000)]
    pub max_nodes: usize,
}

/// The app to read: by bundle id, or by pid for a bare binary such as the dev desktop app,
/// which macOS lists with no bundle id.
#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
pub struct AppTarget {
    #[arg(long)]
    bundle_id: Option<String>,
    #[arg(long)]
    pid: Option<i32>,
}

pub enum App<'scope> {
    BundleId(&'scope str),
    Pid(i32),
}

impl AppTarget {
    /// Clap's group holds exactly one of the two, so the last arm never runs.
    #[must_use]
    pub fn app(&self) -> App<'_> {
        match (&self.bundle_id, self.pid) {
            (Some(bundle_id), _) => App::BundleId(bundle_id),
            (None, Some(pid)) => App::Pid(pid),
            (None, None) => unreachable!("clap requires --bundle-id or --pid"),
        }
    }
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
