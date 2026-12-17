use std::path::Path;

use crate::config::WikiConfig;
use crate::edit_plan::{DryRunOutput, EditPlan, EditPlanMode};
use crate::error::WikiError;
use crate::link_rewrite;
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

    let renamed_in = |rel_path: &Path| {
        dirs.as_ref()
            .is_none_or(|dir_filter| WikiConfig::matches_dirs(rel_path, dir_filter))
    };
    plan.add_scannable_edits(wiki, |file_path, source| {
        let mut file_edits =
            link_rewrite::retarget_headings(wiki, file_path, old_name, new_name, &renamed_in)?;
        if !renamed_in(wiki.rel_path(file_path)) {
            return Ok(file_edits);
        }
        for heading in wiki.file(file_path)?.headings() {
            if !heading.text.eq_ignore_ascii_case(old_name) {
                continue;
            }
            // The heading range includes the `## ` prefix.
            let heading_source = &source[heading.byte_range.clone()];
            if let Some(text_offset) = heading_source.find(&heading.text) {
                let start = heading.byte_range.start + text_offset;
                file_edits.push((
                    TextSpan::Source(start..start + heading.text.len()),
                    new_name.to_owned(),
                ));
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
