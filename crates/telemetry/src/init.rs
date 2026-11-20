//! The subscriber each process installs once, and the calls that reach it later.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use tracing::{Level, Metadata};
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::{Context, Filter, SubscriberExt as _};
use tracing_subscriber::util::SubscriberInitExt as _;
use tracing_subscriber::{Layer as _, Registry, reload};

use crate::field_policy::Origin;
use crate::line::LineLayer;
use crate::log_file::{DailyLogFile, FileSink, Pruned};
use crate::panic_hook::{PanicTarget, install_panic_hook};
use crate::private_file::redacted_path;
use crate::recorder::{DumpError, DumpReason, FlightRecorder};
use crate::resource::{Resource, Service};
use crate::span_context::SpanContextLayer;
use crate::trace::SpanIds;

/// The folder under the log folder that holds `Text` fields, never uploaded.
const TEXT_FOLDER: &str = "text";

/// Dependencies kept only at or above their own level. rmcp writes two INFO lines per stateless
/// MCP request, and WARN lines whose fields (`host`, `origin`, `id`, `error`) are not in the
/// registry; its ERROR lines still matter.
const DEPENDENCY_FLOORS: [(&str, Level); 1] = [("rmcp", Level::ERROR)];

/// What a layer keeps: INFO and above from every crate, and DEBUG from the workspace's own
/// crates when `is_workspace_debug`. Dependencies' DEBUG output (HTTP, TLS, SQL) would fill the
/// ring in seconds. A dependency in [`DEPENDENCY_FLOORS`] keeps its floor and above only.
#[derive(Debug, Clone, Copy)]
struct LevelRule {
    is_workspace_debug: bool,
}

impl LevelRule {
    fn keeps(self, metadata: &Metadata<'_>) -> bool {
        let level = *metadata.level();
        if let Some(floor) = dependency_floor(metadata.target()) {
            return level <= floor;
        }
        level <= Level::INFO
            || (self.is_workspace_debug
                && level == Level::DEBUG
                && Origin::of(metadata) == Origin::Workspace)
    }
}

fn dependency_floor(target: &str) -> Option<Level> {
    DEPENDENCY_FLOORS.iter().find_map(|(crate_name, floor)| {
        let is_in_crate = target
            .strip_prefix(crate_name)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"));
        is_in_crate.then_some(*floor)
    })
}

impl<S> Filter<S> for LevelRule {
    fn enabled(&self, metadata: &Metadata<'_>, _context: &Context<'_, S>) -> bool {
        self.keeps(metadata)
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(if self.is_workspace_debug {
            LevelFilter::DEBUG
        } else {
            LevelFilter::INFO
        })
    }
}

/// The log file's rule at its current level, which [`FileLevelHandle`] turns.
pub(crate) struct FileRule {
    /// Owns the rule: the handle holds it weakly.
    _owner: reload::Layer<LevelRule, Registry>,
    handle: reload::Handle<LevelRule, Registry>,
}

impl FileRule {
    pub(crate) fn keeps(&self, metadata: &Metadata<'_>) -> bool {
        self.handle
            .with_current(|rule| rule.keeps(metadata))
            .unwrap_or(false)
    }
}

/// Where the log file layer writes.
#[derive(Debug, Clone)]
pub enum LogSink {
    /// `<dir>/<service>-<UTC date>.jsonl`, and `Text` fields in `<dir>/text/`. Both 0600, kept
    /// 14 days and at most 1 GB per service.
    DailyFiles { dir: PathBuf },
    /// Stderr, for a process run by hand. `Text` fields are dropped.
    Stderr,
}

#[derive(Debug, Clone)]
pub struct TelemetryConfig {
    pub service: Service,
    /// The binary's version, `env!("CARGO_PKG_VERSION")`.
    pub service_version: &'static str,
    pub log_sink: LogSink,
    /// A panic dumps the recorder into a new folder here. `None` keeps a panic in the log only.
    pub panic_dump_dir: Option<PathBuf>,
}

/// What the log file keeps. The recorder keeps DEBUG either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileLevel {
    Info,
    /// The workspace's own DEBUG lines too, as the recorder keeps them.
    Debug,
}

/// Turns the log file's level at run time.
#[derive(Clone)]
pub struct FileLevelHandle(reload::Handle<LevelRule, Registry>);

impl FileLevelHandle {
    /// # Errors
    ///
    /// Fails only when the subscriber is gone, which happens at process exit.
    pub fn set(&self, level: FileLevel) -> Result<(), reload::Error> {
        self.0.reload(file_rule(level))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum InitError {
    #[error("could not open the log file: {0}")]
    LogFile(#[from] std::io::Error),
    #[error("logging was set up twice: {0}")]
    AlreadySet(#[from] tracing_subscriber::util::TryInitError),
}

struct Installed {
    service: Service,
    recorder: Arc<FlightRecorder>,
}

static INSTALLED: OnceLock<Installed> = OnceLock::new();

/// Installs the subscriber and the panic hook. Call once, before anything logs.
///
/// # Errors
///
/// Fails when the log folder cannot be written, or when a subscriber is already installed.
pub fn init(config: TelemetryConfig) -> Result<FileLevelHandle, InitError> {
    let resource = Arc::new(Resource::of_this_process(
        config.service,
        config.service_version,
    ));
    let (file_sink, text_sink, pruned) = open_sinks(&config, &resource)?;
    let recorder = Arc::new(FlightRecorder::new(Arc::clone(&resource)));
    let (file_rule_owner, file_level) = reload::Layer::new(file_rule(FileLevel::Info));
    let layers = vec![
        SpanContextLayer::new(SpanIds::new(resource.span_id_seed()))
            .with_filter(recorder_rule())
            .boxed(),
        LineLayer {
            file: file_sink,
            file_rule: FileRule {
                _owner: file_rule_owner,
                handle: file_level.clone(),
            },
            recorder: Arc::clone(&recorder),
            text: text_sink,
            resource: Arc::clone(&resource),
        }
        .with_filter(recorder_rule())
        .boxed(),
    ];
    tracing_subscriber::registry().with(layers).try_init()?;
    // Now that the subscriber runs, so each removal is logged.
    for removed in pruned {
        removed.log();
    }
    let _first_init = INSTALLED.set(Installed {
        service: config.service,
        recorder,
    });
    let log_dir = match &config.log_sink {
        LogSink::DailyFiles { dir } => Some(dir.clone()),
        LogSink::Stderr => None,
    };
    install_panic_hook(PanicTarget {
        service: config.service,
        text_dir: log_dir.as_ref().map(|dir| dir.join(TEXT_FOLDER)),
        log_dir,
        panic_dump_dir: config.panic_dump_dir,
        resource: Arc::clone(&resource),
    });
    tracing::info!(
        service.name = config.service.name(),
        service.version = config.service_version,
        service.instance.id = resource.instance_id,
        process.pid = resource.pid,
        "telemetry started"
    );
    Ok(FileLevelHandle(file_level))
}

/// Writes the recorder's lines since the last dump into `path`, after a line with `reason`.
/// Returns how many lines it added.
///
/// # Errors
///
/// Fails before `init`, or when the file cannot be written.
pub fn dump_recorder(path: &Path, reason: DumpReason) -> Result<usize, DumpError> {
    let installed = INSTALLED.get().ok_or(DumpError::NotStarted)?;
    installed.recorder.dump(path, reason)
}

/// Dumps the recorder into `folder/recorder-<service>.jsonl` and returns that path.
///
/// # Errors
///
/// Fails before `init`, or when the file cannot be written.
pub(crate) fn dump_recorder_into(folder: &Path, reason: DumpReason) -> Result<PathBuf, DumpError> {
    let installed = INSTALLED.get().ok_or(DumpError::NotStarted)?;
    let path = folder.join(installed.service.recorder_file_name());
    let line_count = installed.recorder.dump(&path, reason)?;
    tracing::info!(
        file.path = %redacted_path(&path),
        recorder.reason = reason.as_str(),
        recorder.line_count = line_count,
        "dumped the flight recorder"
    );
    Ok(path)
}

type Sinks = (FileSink, Option<DailyLogFile>, Vec<Pruned>);

// The daily log file and the text file, or stderr with no text file.
fn open_sinks(config: &TelemetryConfig, resource: &Arc<Resource>) -> std::io::Result<Sinks> {
    Ok(match &config.log_sink {
        LogSink::DailyFiles { dir } => {
            let (file, file_pruned) =
                DailyLogFile::open(dir.clone(), config.service, Arc::clone(resource))?;
            let (text, text_pruned) =
                DailyLogFile::open(dir.join(TEXT_FOLDER), config.service, Arc::clone(resource))?;
            (
                FileSink::Daily(file),
                Some(text),
                vec![file_pruned, text_pruned],
            )
        }
        LogSink::Stderr => (FileSink::Stderr, None, Vec::new()),
    })
}

fn file_rule(level: FileLevel) -> LevelRule {
    match level {
        FileLevel::Info => LevelRule {
            is_workspace_debug: false,
        },
        FileLevel::Debug => recorder_rule(),
    }
}

fn recorder_rule() -> LevelRule {
    LevelRule {
        is_workspace_debug: true,
    }
}
