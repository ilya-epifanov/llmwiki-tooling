use crate::config::WikiConfig;
use crate::edit_plan::{DryRunOutput, EditPlan, EditPlanMode};
use crate::error::WikiError;
use crate::page::{LinkFragment, github_heading_anchor};
use crate::text_span::TextSpan;
use crate::wiki::Wiki;

/// Run `sections rename`: rename a heading across the wiki, including fragment references.
pub fn rename(
    wiki: &mut Wiki,
    old_name: &str,
    new_name: &str,
    dirs: &Option<Vec<String>>,
    write: bool,
) -> Result<usize, WikiError> {
    let mut plan = EditPlan::new();

    plan.add_scannable_edits(wiki, |file_path, source| {
        let rel_path = wiki.rel_path(file_path);

        // If dirs filter is set, skip files outside those directories
        if let Some(dir_filter) = dirs
            && !WikiConfig::matches_dirs(rel_path, dir_filter)
        {
            return Ok(Vec::new());
        }

        let mut file_edits = Vec::new();

        let document = wiki.file(file_path)?;

        // Find heading occurrences to rename
        for h in document.headings() {
            if h.text.eq_ignore_ascii_case(old_name) {
                // Replace just the heading text within the heading range.
                // The heading range includes `## ` prefix. Find the text portion.
                let heading_src = &source[h.byte_range.clone()];
                if let Some(text_offset) = heading_src.find(&h.text) {
                    let abs_start = h.byte_range.start + text_offset;
                    let abs_end = abs_start + h.text.len();
                    file_edits.push((TextSpan::Source(abs_start..abs_end), new_name.to_owned()));
                }
            }
        }

        // Find wikilink heading fragment references: [[page#Old Name]] -> [[page#New Name]]
        for link in document.internal_links() {
            if link.page_name().is_some()
                && let Some(LinkFragment::Heading(heading)) = &link.fragment
                && heading.eq_ignore_ascii_case(old_name)
            {
                let old_text = document.text(&link.span);
                let new_text = old_text.replace(heading.as_str(), new_name);
                if new_text != old_text {
                    file_edits.push((link.span.clone(), new_text));
                }
            }
        }

        let old_anchor = github_heading_anchor(old_name);
        let new_anchor = github_heading_anchor(new_name);
        for link in document.markdown_links() {
            let Some((_, fragment)) = link.destination.split_once('#') else {
                continue;
            };
            let replacement = if fragment == old_anchor {
                Some(new_anchor.clone())
            } else {
                fragment
                    .strip_prefix(&old_anchor)
                    .filter(|suffix| {
                        suffix.strip_prefix('-').is_some_and(|number| {
                            number.chars().all(|character| character.is_ascii_digit())
                        })
                    })
                    .map(|suffix| format!("{new_anchor}{suffix}"))
            };
            if let Some(replacement) = replacement {
                let end = link.span.len();
                file_edits.push((link.span.sub(end - fragment.len()..end), replacement));
            }
        }

        Ok(file_edits)
    })?;

    let total_changes = plan.edit_count();
    plan.execute(
        wiki,
        EditPlanMode::from_write_flag(write, DryRunOutput::Diff),
    )?;

    Ok(total_changes)
}
