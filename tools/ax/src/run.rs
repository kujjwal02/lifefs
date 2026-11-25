//! Runs one command against the app and shapes its JSON answer.

use std::ops::ControlFlow;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use lifefs_accessibility::{
    AttributeValue, AxFailure, Element, RunningApp, is_trusted, running_app, running_app_at,
};
use serde_json::{Value, json};

use crate::Answer;
use crate::command::{Action, Cli, Command, Find, Scope};
use crate::look::{Look, Looked, Roots, Want, look_until};
use crate::selector::{AppTarget, Root, Selector};
use crate::walk::{Seen, WalkStop, walk};

const STATE_ATTRIBUTES: [&str; 3] = ["AXValue", "AXEnabled", "AXSelected"];

pub fn run(cli: &Cli) -> Answer {
    match &cli.command {
        Command::Trust => {
            let is_granted = is_trusted();
            answer(json!({"trusted": is_granted}), is_granted)
        }
        Command::App { app } => match running(app) {
            Some(app) => answer(
                json!({"running": true, "pid": app.pid, "version": app.version}),
                true,
            ),
            None => answer(json!({"running": false}), false),
        },
        Command::List { scope } => with_roots(scope, |roots| list(roots, scope)),
        Command::Press {
            scope,
            find,
            action,
        } => with_selector(scope, find, |roots, selector| {
            press(roots, selector, scope, *action)
        }),
        Command::State { scope, find } => {
            with_selector(scope, find, |roots, selector| state(roots, selector, scope))
        }
        Command::Wait { scope, find, gone } => {
            let want = if *gone { Want::Gone } else { Want::Present };
            with_selector(scope, find, |roots, selector| {
                wait(roots, selector, scope, want)
            })
        }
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

fn unanswered(failure: AxFailure, nodes_read: usize, started: Instant) -> Answer {
    Answer {
        line: json!({"error": "the app did not answer", "ax_error": failure.code(),
                     "nodes_read": nodes_read, "elapsed_ms": elapsed_ms(started)}),
        exit: ExitCode::from(2),
    }
}

/// Checks the permission and the app once, then hands a root finder to `body`.
fn with_roots(scope: &Scope, body: impl FnOnce(&Roots<'_>) -> Answer) -> Answer {
    if !is_trusted() {
        return refused(
            "this terminal has no Accessibility permission: System Settings > \
                        Privacy & Security > Accessibility",
        );
    }
    let Some(running) = running(&scope.app) else {
        return refused(&format!("no running app matches --app {}", scope.app));
    };
    let app = match Element::application(running.pid) {
        Ok(app) => app,
        Err(failure) => {
            return refused(&format!(
                "the app refused the messaging timeout: AXError {}",
                failure.code()
            ));
        }
    };
    // Electron builds its tree only for a client that asks. Other apps, such as the lifefs
    // desktop, refuse the attribute and build their tree anyway, so a refusal is no error.
    match app.enable_manual_accessibility() {
        Ok(()) | Err(_) => {}
    }
    body(&|| roots_of(&app, &scope.root))
}

fn with_selector(
    scope: &Scope,
    find: &Find,
    body: impl FnOnce(&Roots<'_>, &Selector) -> Answer,
) -> Answer {
    match find.selector() {
        Ok(selector) => with_roots(scope, |roots| body(roots, &selector)),
        Err(error) => refused(&error),
    }
}

fn running(target: &AppTarget) -> Option<RunningApp> {
    match target {
        AppTarget::Bundle(bundle_id) => running_app(bundle_id),
        AppTarget::Executable(path) => running_app_at(path),
    }
}

/// The elements a walk starts from. A window that does not exist is no root; a failed read is
/// an error, so a busy or gone app is not reported as "not found".
fn roots_of(app: &Element, root: &Root) -> Result<Vec<Element>, AxFailure> {
    Ok(match root {
        Root::MainWindow => app.element("AXMainWindow")?.into_iter().collect(),
        Root::FocusedWindow => app.element("AXFocusedWindow")?.into_iter().collect(),
        Root::AnyWindow => app.windows()?,
        Root::MenuExtras => app.element("AXExtrasMenuBar")?.into_iter().collect(),
        Root::WindowTitle(prefix) => app
            .windows()?
            .into_iter()
            .filter(|window| {
                window
                    .title()
                    .is_some_and(|title| title.starts_with(prefix))
            })
            .take(1)
            .collect(),
    })
}

fn deadline_of(scope: &Scope, started: Instant) -> Instant {
    started + Duration::from_millis(scope.timeout_ms)
}

fn described(seen: &Seen) -> Value {
    json!({"role": seen.role, "dom_id": seen.dom_id, "description": seen.description,
           "title": seen.title, "depth": seen.depth})
}

fn list(roots: &Roots<'_>, scope: &Scope) -> Answer {
    let started = Instant::now();
    let roots = match roots() {
        Ok(roots) => roots,
        Err(failure) => return unanswered(failure, 0, started),
    };
    let mut controls = Vec::new();
    let end = walk(
        roots,
        scope.max_nodes,
        deadline_of(scope, started),
        |seen| {
            if seen.is_nameable() {
                controls.push(described(seen));
            }
            ControlFlow::<()>::Continue(())
        },
    );
    let is_complete = match end.stop {
        WalkStop::Found(()) | WalkStop::Done => true,
        WalkStop::OutOfTime => false,
        WalkStop::AppBusy => return unanswered(AxFailure::Busy, end.nodes_read, started),
    };
    let is_found = !controls.is_empty();
    answer(
        json!({"controls": controls, "complete": is_complete, "nodes_read": end.nodes_read,
               "elapsed_ms": elapsed_ms(started)}),
        is_found,
    )
}

fn press(roots: &Roots<'_>, selector: &Selector, scope: &Scope, action: Action) -> Answer {
    let started = Instant::now();
    let deadline = deadline_of(scope, started);
    let Looked { look, nodes_read } =
        look_until(roots, selector, scope.max_nodes, deadline, Want::Present);
    let seen = match look {
        Look::Found(seen) => seen,
        Look::Absent | Look::Cut => {
            return answer(
                json!({"pressed": false, "reason": "not found", "nodes_read": nodes_read,
                       "elapsed_ms": elapsed_ms(started)}),
                false,
            );
        }
        Look::Unanswered(failure) => return unanswered(failure, nodes_read, started),
    };
    // A press that opens a menu holds the app until the menu closes, so the call can time out
    // after the press took. The caller checks the effect it expects.
    let press = match seen.element.perform(action.ax_name()) {
        Ok(()) => "sent",
        Err(AxFailure::Busy) => "sent_unanswered",
        Err(AxFailure::Gone | AxFailure::NoValue | AxFailure::Refused(_)) => "refused",
    };
    answer(
        json!({"pressed": press != "refused", "press": press, "control": described(&seen),
               "nodes_read": nodes_read, "elapsed_ms": elapsed_ms(started)}),
        press != "refused",
    )
}

fn state(roots: &Roots<'_>, selector: &Selector, scope: &Scope) -> Answer {
    let started = Instant::now();
    let deadline = deadline_of(scope, started);
    let Looked { look, nodes_read } =
        look_until(roots, selector, scope.max_nodes, deadline, Want::Either);
    let seen = match look {
        Look::Found(seen) => seen,
        Look::Absent | Look::Cut => {
            return answer(
                json!({"found": false, "nodes_read": nodes_read,
                       "elapsed_ms": elapsed_ms(started)}),
                false,
            );
        }
        Look::Unanswered(failure) => return unanswered(failure, nodes_read, started),
    };
    let mut values = match seen.element.read(&STATE_ATTRIBUTES) {
        Ok(values) => values.into_iter(),
        Err(failure) => return unanswered(failure, nodes_read, started),
    };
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

fn wait(roots: &Roots<'_>, selector: &Selector, scope: &Scope, want: Want) -> Answer {
    let started = Instant::now();
    let deadline = deadline_of(scope, started);
    let Looked { look, nodes_read } = look_until(roots, selector, scope.max_nodes, deadline, want);
    let (found, is_done) = match (&look, want) {
        (Look::Found(seen), Want::Present | Want::Either) => (Some(described(seen)), true),
        (Look::Found(seen), Want::Gone) => (Some(described(seen)), false),
        (Look::Absent, Want::Gone | Want::Either) => (None, true),
        (Look::Absent | Look::Cut, Want::Present) | (Look::Cut, Want::Gone | Want::Either) => {
            (None, false)
        }
        (Look::Unanswered(failure), Want::Present | Want::Gone | Want::Either) => {
            return unanswered(*failure, nodes_read, started);
        }
    };
    answer(
        json!({"found": found, "gone": matches!(look, Look::Absent), "nodes_read": nodes_read,
               "elapsed_ms": elapsed_ms(started)}),
        is_done,
    )
}

fn json_of(value: Option<AttributeValue>) -> Value {
    match value {
        Some(AttributeValue::Text(text)) => Value::from(text),
        Some(AttributeValue::Flag(flag)) => Value::from(flag),
        Some(AttributeValue::Number(number)) => Value::from(number),
        Some(AttributeValue::Element(_) | AttributeValue::List { .. } | AttributeValue::Other)
        | None => Value::Null,
    }
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
