//! Runs one command against the app and shapes its JSON answer.

use std::ops::ControlFlow;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use lifefs_accessibility::{AttributeValue, Element, is_trusted, running_app};
use serde_json::{Value, json};

use crate::Answer;
use crate::command::{Action, App, Cli, Command, Find, Scope};
use crate::selector::{Root, Selector};
use crate::walk::{Seen, walk};

const POLL_INTERVAL: Duration = Duration::from_millis(100);
const STATE_ATTRIBUTES: [&str; 3] = ["AXValue", "AXEnabled", "AXSelected"];

pub fn run(cli: &Cli) -> Answer {
    match &cli.command {
        Command::Trust => {
            let is_granted = is_trusted();
            answer(json!({"trusted": is_granted}), is_granted)
        }
        Command::App { bundle_id } => match running_app(bundle_id) {
            Some(app) => answer(
                json!({"running": true, "pid": app.pid, "version": app.version}),
                true,
            ),
            None => answer(json!({"running": false}), false),
        },
        Command::List { scope } => with_roots(scope, |roots| list(roots, scope.max_nodes)),
        Command::Press {
            scope,
            find,
            action,
            timeout_ms,
        } => with_selector(scope, find, |roots, selector| {
            press(roots, selector, *action, scope.max_nodes, *timeout_ms)
        }),
        Command::State { scope, find } => with_selector(scope, find, |roots, selector| {
            state(&roots(), selector, scope.max_nodes)
        }),
        Command::Wait {
            scope,
            find,
            gone,
            timeout_ms,
        } => with_selector(scope, find, |roots, selector| {
            wait(roots, selector, scope.max_nodes, *gone, *timeout_ms)
        }),
    }
}

fn answer(line: Value, is_found: bool) -> Answer {
    Answer {
        line,
        exit: if is_found {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        },
    }
}

fn refused(error: &str) -> Answer {
    Answer {
        line: json!({"error": error}),
        exit: ExitCode::from(2),
    }
}

/// Checks the permission and the app once, then hands a root finder to `body`. Roots are found
/// again on each call, so a window that opens during a wait is seen.
fn with_roots(scope: &Scope, body: impl FnOnce(&dyn Fn() -> Vec<Element>) -> Answer) -> Answer {
    if !is_trusted() {
        return refused(
            "this terminal has no Accessibility permission: System Settings > \
                        Privacy & Security > Accessibility",
        );
    }
    let pid = match scope.app.app() {
        App::Pid(pid) => pid,
        App::BundleId(bundle_id) => match running_app(bundle_id) {
            Some(app) => app.pid,
            None => return refused(&format!("no running app has bundle id {bundle_id}")),
        },
    };
    let app = Element::application(pid);
    // Electron builds its tree only for a client that asks; other apps ignore the attribute.
    app.enable_manual_accessibility();
    body(&|| roots_of(&app, &scope.root))
}

fn with_selector(
    scope: &Scope,
    find: &Find,
    body: impl FnOnce(&dyn Fn() -> Vec<Element>, &Selector) -> Answer,
) -> Answer {
    match find.selector() {
        Ok(selector) => with_roots(scope, |roots| body(roots, &selector)),
        Err(error) => refused(&error),
    }
}

fn roots_of(app: &Element, root: &Root) -> Vec<Element> {
    match root {
        Root::MainWindow => app.element("AXMainWindow").into_iter().collect(),
        Root::FocusedWindow => app.element("AXFocusedWindow").into_iter().collect(),
        Root::AnyWindow => app.windows().unwrap_or_default(),
        Root::MenuExtras => app.element("AXExtrasMenuBar").into_iter().collect(),
        Root::WindowTitle(prefix) => app
            .windows()
            .unwrap_or_default()
            .into_iter()
            .filter(|window| {
                window
                    .title()
                    .is_some_and(|title| title.starts_with(prefix))
            })
            .take(1)
            .collect(),
    }
}

fn described(seen: &Seen) -> Value {
    json!({"role": seen.role, "dom_id": seen.dom_id, "description": seen.description,
           "title": seen.title, "depth": seen.depth})
}

fn list(roots: &dyn Fn() -> Vec<Element>, max_nodes: usize) -> Answer {
    let started = Instant::now();
    let mut controls = Vec::new();
    let end = walk(roots(), max_nodes, |seen| {
        if seen.is_nameable() {
            controls.push(described(seen));
        }
        ControlFlow::<()>::Continue(())
    });
    let is_found = !controls.is_empty();
    answer(
        json!({"controls": controls, "nodes_read": end.nodes_read,
               "elapsed_ms": elapsed_ms(started)}),
        is_found,
    )
}

/// The first match, with the count of elements read.
fn first_match(
    roots: Vec<Element>,
    selector: &Selector,
    max_nodes: usize,
) -> (Option<Seen>, usize) {
    let end = walk(roots, max_nodes, |seen| {
        if seen.matches(selector) {
            ControlFlow::Break(Seen {
                element: seen.element.clone(),
                role: seen.role.clone(),
                dom_id: seen.dom_id.clone(),
                description: seen.description.clone(),
                title: seen.title.clone(),
                depth: seen.depth,
            })
        } else {
            ControlFlow::Continue(())
        }
    });
    (end.found, end.nodes_read)
}

/// Walks again every 100 ms until `is_done` holds for the walk's match, or the time is up.
fn poll(
    roots: &dyn Fn() -> Vec<Element>,
    selector: &Selector,
    max_nodes: usize,
    timeout_ms: u64,
    is_done: impl Fn(Option<&Seen>) -> bool,
) -> (Option<Seen>, usize, bool) {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        let (found, nodes_read) = first_match(roots(), selector, max_nodes);
        if is_done(found.as_ref()) {
            return (found, nodes_read, true);
        }
        if Instant::now() >= deadline {
            return (found, nodes_read, false);
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn press(
    roots: &dyn Fn() -> Vec<Element>,
    selector: &Selector,
    action: Action,
    max_nodes: usize,
    timeout_ms: u64,
) -> Answer {
    let started = Instant::now();
    let (found, nodes_read, _) = poll(roots, selector, max_nodes, timeout_ms, |found| {
        found.is_some()
    });
    let Some(seen) = found else {
        return answer(
            json!({"pressed": false, "reason": "not found", "nodes_read": nodes_read,
                   "elapsed_ms": elapsed_ms(started)}),
            false,
        );
    };
    // A press that opens a menu holds the app until the menu closes, so the call can time out
    // after the press took. The caller checks the effect it expects.
    let press = match act(&seen.element, action) {
        Ok(()) => "sent",
        Err(failure) if failure.is_busy() => "sent_unanswered",
        Err(_) => "refused",
    };
    answer(
        json!({"pressed": press != "refused", "press": press, "control": described(&seen),
               "nodes_read": nodes_read, "elapsed_ms": elapsed_ms(started)}),
        press != "refused",
    )
}

fn state(roots: &[Element], selector: &Selector, max_nodes: usize) -> Answer {
    let started = Instant::now();
    let (found, nodes_read) = first_match(roots.to_vec(), selector, max_nodes);
    let Some(seen) = found else {
        return answer(
            json!({"found": false, "nodes_read": nodes_read, "elapsed_ms": elapsed_ms(started)}),
            false,
        );
    };
    let mut values = seen
        .element
        .read(&STATE_ATTRIBUTES)
        .unwrap_or_default()
        .into_iter();
    let value = json_of(values.next());
    let is_enabled = json_of(values.next());
    let is_selected = json_of(values.next());
    answer(
        json!({"found": true, "control": described(&seen), "value": value,
               "enabled": is_enabled, "selected": is_selected, "nodes_read": nodes_read,
               "elapsed_ms": elapsed_ms(started)}),
        true,
    )
}

fn wait(
    roots: &dyn Fn() -> Vec<Element>,
    selector: &Selector,
    max_nodes: usize,
    is_gone_wanted: bool,
    timeout_ms: u64,
) -> Answer {
    let started = Instant::now();
    let (found, nodes_read, is_done) = poll(roots, selector, max_nodes, timeout_ms, |found| {
        found.is_some() != is_gone_wanted
    });
    answer(
        json!({"found": found.as_ref().map(described), "gone": found.is_none(),
               "nodes_read": nodes_read, "elapsed_ms": elapsed_ms(started)}),
        is_done,
    )
}

fn json_of(value: Option<AttributeValue>) -> Value {
    match value {
        Some(AttributeValue::Text(text)) => Value::from(text),
        Some(AttributeValue::Flag(flag)) => Value::from(flag),
        Some(AttributeValue::Number(number)) => Value::from(number),
        Some(
            AttributeValue::Missing
            | AttributeValue::Element(_)
            | AttributeValue::List { .. }
            | AttributeValue::Other,
        )
        | None => Value::Null,
    }
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn act(element: &Element, action: Action) -> Result<(), lifefs_accessibility::AxFailure> {
    match action {
        Action::Press => element.perform("AXPress"),
        Action::Cancel => element.perform("AXCancel"),
        Action::ShowMenu => element.perform("AXShowMenu"),
        Action::Click => element.click(),
    }
}
