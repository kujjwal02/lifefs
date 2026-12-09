//! Reads every telemetry line of a saved bundle into one list sorted by time.
//!
//! A bundle is a folder of `.jsonl` files, searched in every subfolder, or one `.jsonl` file.
//! Lines follow the telemetry line format.
//!
//! The same line can sit in two files: a report copies lines of the daily log, and a process
//! writes an event to two sinks. Two lines are the same line when they hold the same fields and
//! values, in any key order and spacing, so each is kept once.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, bail};
use serde_json::{Map, Value};
use telemetry::parsed::{Line, parse_record};

/// Bad lines named one by one in the notes; the rest are only counted.
const BAD_LINES_NAMED: usize = 5;

pub(crate) struct Bundle {
    /// Every line, oldest first. Lines of one time keep their file order.
    pub lines: Vec<Line>,
    /// What the reader left out, for the caller to tell the user.
    pub notes: Vec<String>,
}

impl Bundle {
    /// # Errors
    ///
    /// A path that is not a readable folder or file, a folder with no `.jsonl` file, or a
    /// file that cannot be read.
    pub(crate) fn read(path: &Path) -> anyhow::Result<Self> {
        let files = jsonl_files(path)?;
        if files.is_empty() {
            bail!("no .jsonl files in {}", path.display());
        }
        let mut reader = Reader::default();
        for file in &files {
            reader.read_file(file)?;
        }
        let mut notes = reader.bad_line_notes;
        if reader.unreadable_line_count > 0 || reader.bad_line_count > 0 {
            notes.push(format!(
                "skipped {} lines that are not JSON objects and {} lines that do not follow the \
                 telemetry line format",
                reader.unreadable_line_count, reader.bad_line_count
            ));
        }
        let mut lines = reader.lines;
        // The sort is stable, so lines of one time keep the order the files gave them.
        lines.sort_by_key(|line| line.at);
        Ok(Self { lines, notes })
    }
}

#[derive(Default)]
struct Reader {
    lines: Vec<Line>,
    seen: HashSet<String>,
    unreadable_line_count: usize,
    bad_line_count: usize,
    bad_line_notes: Vec<String>,
}

impl Reader {
    fn read_file(&mut self, path: &Path) -> anyhow::Result<()> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("could not read {}", path.display()))?;
        for (index, text_line) in text.lines().enumerate() {
            let text_line = text_line.trim();
            if text_line.is_empty() {
                continue;
            }
            let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(text_line) else {
                self.unreadable_line_count += 1;
                continue;
            };
            if !self.seen.insert(canonical_text(&fields)) {
                continue;
            }
            match parse_record(fields) {
                Ok(line) => self.lines.push(line),
                Err(error) => {
                    // One line a newer or broken writer wrote must not hide the rest.
                    if self.bad_line_count < BAD_LINES_NAMED {
                        self.bad_line_notes.push(format!(
                            "skipped {} line {}: {error}",
                            path.display(),
                            index + 1
                        ));
                    }
                    self.bad_line_count += 1;
                }
            }
        }
        Ok(())
    }
}

/// Every `.jsonl` file under `path` in name order, or `path` itself when it is a file.
fn jsonl_files(path: &Path) -> anyhow::Result<Vec<PathBuf>> {
    if path.is_file() {
        return Ok(vec![path.to_path_buf()]);
    }
    let mut files = Vec::new();
    let mut folders = vec![path.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let entries = std::fs::read_dir(&folder)
            .with_context(|| format!("could not list {}", folder.display()))?;
        for entry in entries {
            let entry_path = entry?.path();
            if entry_path.is_dir() {
                folders.push(entry_path);
            } else if entry_path
                .extension()
                .is_some_and(|extension| extension == "jsonl")
            {
                files.push(entry_path);
            }
        }
    }
    files.sort();
    Ok(files)
}

/// The line's fields with every object's keys sorted, so equal lines have equal text.
fn canonical_text(fields: &Map<String, Value>) -> String {
    let mut text = String::new();
    write_canonical_object(&mut text, fields);
    text
}

fn write_canonical_object(text: &mut String, fields: &Map<String, Value>) {
    let mut sorted: Vec<(&String, &Value)> = fields.iter().collect();
    sorted.sort_unstable_by_key(|(key, _)| *key);
    text.push('{');
    for (index, (key, field)) in sorted.into_iter().enumerate() {
        if index > 0 {
            text.push(',');
        }
        text.push_str(&Value::String(key.clone()).to_string());
        text.push(':');
        write_canonical(text, field);
    }
    text.push('}');
}

fn write_canonical(text: &mut String, value: &Value) {
    match value {
        Value::Object(fields) => write_canonical_object(text, fields),
        Value::Array(elements) => {
            text.push('[');
            for (index, element) in elements.iter().enumerate() {
                if index > 0 {
                    text.push(',');
                }
                write_canonical(text, element);
            }
            text.push(']');
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {
            text.push_str(&value.to_string());
        }
    }
}
