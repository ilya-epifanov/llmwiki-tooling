//! Checks of Markdown reference definitions.

use std::path::Path;

use crate::check::Finding;
use crate::error::WikiError;
use crate::markdown_document::{MarkdownDocument, MarkdownReferenceDefinition};
use crate::markdown_links::reference_labels_match;
use crate::wiki::Wiki;

/// Reference definitions whose label names one page but whose destination is
/// another.
pub(crate) fn conflicting_definitions(wiki: &Wiki) -> Result<Vec<Finding>, WikiError> {
    let mut findings = Vec::new();
    for file_path in wiki.scannable_files() {
        let document = wiki.file(file_path)?;
        for definition in document.reference_definitions() {
            if let Some((named, _)) = wiki.find(&definition.label)
                && let Some((target, _)) = wiki.resolve_path(
                    file_path,
                    definition.destination.split('#').next().unwrap_or_default(),
                )
                && named != target
            {
                findings.push(
                    definition_finding(
                        wiki.rel_path(file_path),
                        document,
                        definition,
                        "conflicting-definition",
                    )
                    .with_detail(format!(
                        "label names {}, but the destination is {}",
                        wiki.display_name(named).unwrap_or(named.as_str()),
                        wiki.display_name(target).unwrap_or(target.as_str()),
                    )),
                );
            }
        }
    }
    Ok(findings)
}

/// Reference definitions no link or image uses.
pub(crate) fn unused_definitions(wiki: &Wiki) -> Result<Vec<Finding>, WikiError> {
    let mut findings = Vec::new();
    for file_path in wiki.scannable_files() {
        let document = wiki.file(file_path)?;
        for definition in document.reference_definitions() {
            if !document
                .reference_uses()
                .iter()
                .any(|label| reference_labels_match(label, &definition.label))
            {
                findings.push(definition_finding(
                    wiki.rel_path(file_path),
                    document,
                    definition,
                    "unused-definition",
                ));
            }
        }
    }
    Ok(findings)
}

/// A finding located at `definition`, quoting it.
fn definition_finding(
    rel_path: &Path,
    document: &MarkdownDocument,
    definition: &MarkdownReferenceDefinition,
    tag: &str,
) -> Finding {
    Finding::new(
        rel_path,
        tag,
        document.source()[definition.byte_range.clone()]
            .trim()
            .to_owned(),
    )
    .at(document.location(definition.byte_range.start))
}
