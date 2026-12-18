//! Checks that report findings, and the one place findings are printed.
//!
//! Output contract (docs/adr/0002-findings-output-contract.md): each finding is
//! one stdout line `path[:line:col]: severity[tag]: message`, optionally
//! followed by `  -> detail`; the summary goes to stderr.

pub(crate) mod definitions;
pub(crate) mod links;
pub(crate) mod pattern;
pub(crate) mod rules;
pub(crate) mod scope;

use std::borrow::Cow;
use std::path::PathBuf;

use crate::config::Severity;
use crate::markdown_document::Location;

/// One problem a check reports, about one file and optionally one place in it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Finding {
    /// Path relative to the wiki root.
    pub(crate) path: PathBuf,
    pub(crate) location: Option<Location>,
    pub(crate) tag: String,
    pub(crate) message: String,
    /// Explanation printed on its own line.
    pub(crate) detail: Option<String>,
}

impl Finding {
    pub(crate) fn new(path: impl Into<PathBuf>, tag: impl Into<String>, message: String) -> Self {
        Self {
            path: path.into(),
            location: None,
            tag: tag.into(),
            message,
            detail: None,
        }
    }

    pub(crate) fn at(self, location: Location) -> Self {
        Self {
            location: Some(location),
            ..self
        }
    }

    pub(crate) fn with_detail(self, detail: String) -> Self {
        Self {
            detail: Some(detail),
            ..self
        }
    }

    fn line(&self, severity: Severity) -> String {
        let location = self
            .location
            .map(|Location { line, col }| format!(":{line}:{col}"))
            .unwrap_or_default();
        format!(
            "{}{location}: {severity}[{}]: {}",
            self.path.display(),
            self.tag,
            one_line(&self.message)
        )
    }
}

/// `text` on one line: each line break, with the whitespace around it, reads
/// as one space. Messages quote source, which can span lines, but each
/// finding must stay one line of output.
fn one_line(text: &str) -> Cow<'_, str> {
    if !text.contains(['\n', '\r']) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(
        text.split(['\n', '\r'])
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// Number of findings reported at each severity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) errors: usize,
    pub(crate) warnings: usize,
}

/// Print findings sorted by path and place, then a summary. Each finding is
/// labelled with the severity it was reported at.
pub(crate) fn report(results: Vec<(Severity, Vec<Finding>)>) -> Counts {
    let mut findings = results
        .into_iter()
        .flat_map(|(severity, findings)| findings.into_iter().map(move |f| (f, severity)))
        .collect::<Vec<_>>();
    findings.sort_by(|(a, _), (b, _)| a.cmp(b));

    let mut counts = Counts::default();
    for (finding, severity) in &findings {
        println!("{}", finding.line(*severity));
        if let Some(detail) = &finding.detail {
            println!("  -> {}", one_line(detail));
        }
        match severity {
            Severity::Error => counts.errors += 1,
            Severity::Warn => counts.warnings += 1,
            Severity::Off => {}
        }
    }

    let mut parts = Vec::new();
    if counts.errors > 0 {
        parts.push(format!("{} error(s)", counts.errors));
    }
    if counts.warnings > 0 {
        parts.push(format!("{} warning(s)", counts.warnings));
    }
    if !parts.is_empty() {
        eprintln!("{}", parts.join(", "));
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finding_line_includes_location_only_when_known() {
        let located = Finding::new("docs/a.md", "broken-link", "[[X]]".to_owned())
            .at(Location { line: 3, col: 5 });
        assert_eq!(
            located.line(Severity::Error),
            "docs/a.md:3:5: error[broken-link]: [[X]]"
        );
        let whole_file = Finding::new(
            "docs/a.md",
            "orphan",
            "has no inbound internal links".to_owned(),
        );
        assert_eq!(
            whole_file.line(Severity::Warn),
            "docs/a.md: warn[orphan]: has no inbound internal links"
        );
    }

    #[test]
    fn finding_line_puts_a_multiline_message_on_one_line() {
        let finding = Finding::new("a.md", "broken-link", "[some\n  text](x.md)\r\n".to_owned());
        assert_eq!(
            finding.line(Severity::Error),
            "a.md: error[broken-link]: [some text](x.md)"
        );
    }
}
