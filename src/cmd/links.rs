use crate::check::{self, Finding};
use crate::config::Severity;
use crate::edit_plan::{DryRunOutput, EditPlan, EditPlanMode};
use crate::error::WikiError;
use crate::link_format;
use crate::link_index::LinkIndex;
use crate::mention::AutolinkMatcher;
use crate::wiki::Wiki;

/// Run `links check`: report bare mentions that should be internal links.
/// Returns the number of findings.
pub fn check(wiki: &Wiki) -> Result<usize, WikiError> {
    Ok(report_all(check::links::bare_mentions(wiki)?))
}

/// Run `links fix`: auto-link bare mentions.
pub fn fix(wiki: &mut Wiki, write: bool) -> Result<usize, WikiError> {
    let matcher = AutolinkMatcher::new(wiki.autolink_terms()?);
    let mut total_fixes = 0;

    let mut plan = EditPlan::new();
    plan.add_scannable_edits(wiki, |file_path, _source| {
        let mentions = check::links::bare_mentions_in_file(wiki, &matcher, file_path)?;
        total_fixes += mentions.len();
        link_format::format_mentions(wiki, file_path, &mentions)
    })?;

    plan.execute(
        wiki,
        EditPlanMode::from_write_flag(write, DryRunOutput::Diff),
    )?;

    Ok(total_fixes)
}

/// Run `links format`: convert resolvable internal links to the configured style.
pub fn format(wiki: &mut Wiki, write: bool) -> Result<usize, WikiError> {
    let mut total_edits = 0;
    let mut plan = EditPlan::new();
    plan.add_scannable_edits(wiki, |file_path, _source| {
        let outcome = link_format::format_document(wiki, file_path)?;
        if outcome.skipped > 0 {
            eprintln!(
                "warn: left {} unresolved link(s) unchanged in {}",
                outcome.skipped,
                wiki.rel_path(file_path).display()
            );
        }
        total_edits += outcome.edits.len();
        Ok(outcome.edits)
    })?;
    plan.execute(
        wiki,
        EditPlanMode::from_write_flag(write, DryRunOutput::Diff),
    )?;
    Ok(total_edits)
}

/// Run `links broken`: report broken internal links in managed and unmanaged
/// files. Returns the number of findings.
pub fn broken(wiki: &Wiki) -> Result<usize, WikiError> {
    let index = LinkIndex::build(wiki)?;
    let mut findings = check::links::broken_links(wiki, &index, true)?;
    findings.extend(check::links::broken_links(wiki, &index, false)?);
    Ok(report_all(findings))
}

/// Run `links orphans`: report pages with no inbound internal links. Returns
/// the number of findings.
pub fn orphans(wiki: &Wiki) -> Result<usize, WikiError> {
    let index = LinkIndex::build(wiki)?;
    Ok(report_all(check::links::orphan_pages(wiki, &index)))
}

/// Report the findings of an explicit query. A query ignores configured
/// severities: every finding it returns is an error.
fn report_all(findings: Vec<Finding>) -> usize {
    check::report(vec![(Severity::Error, findings)]).errors
}
