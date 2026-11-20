//! The frontmatter `updated` line. It moves every day, so a note that changed in nothing else
//! counts as unchanged.

/// The note with its frontmatter `updated` line removed.
pub(crate) fn without_updated_key(note: &str) -> String {
    let Some((frontmatter, body)) = split_frontmatter(note) else {
        return note.to_owned();
    };
    let kept: String = frontmatter
        .split_inclusive('\n')
        .filter(|line| !is_updated_line(line))
        .collect();
    format!("---\n{kept}{body}")
}

/// `note` with the `updated` line of `source`. `note` as it is when either has no such line.
pub(crate) fn with_updated_line_of(source: &str, note: &str) -> String {
    let source_line = split_frontmatter(source).and_then(|(frontmatter, _)| {
        frontmatter
            .split_inclusive('\n')
            .find(|line| is_updated_line(line))
    });
    let (Some(source_line), Some((frontmatter, body))) = (source_line, split_frontmatter(note))
    else {
        return note.to_owned();
    };
    let replaced: String = frontmatter
        .split_inclusive('\n')
        .map(|line| {
            if is_updated_line(line) {
                source_line
            } else {
                line
            }
        })
        .collect();
    format!("---\n{replaced}{body}")
}

fn is_updated_line(line: &str) -> bool {
    line.starts_with("updated:")
}

/// The frontmatter lines and the rest from its closing `---` on.
fn split_frontmatter(note: &str) -> Option<(&str, &str)> {
    let rest = note.strip_prefix("---\n")?;
    let end = rest.find("\n---\n")?;
    Some(rest.split_at(end))
}
