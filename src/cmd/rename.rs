use std::path::PathBuf;

use crate::edit_plan::{DryRunOutput, EditPlan, EditPlanMode};
use crate::error::{RenameError, WikiError};
use crate::inventory::MarkdownFileSet;
use crate::link_rewrite::{self, PageMove};
use crate::page::PageId;
use crate::text_span::TextSpan;
use crate::wiki::Wiki;

/// Run `rename <old> <new>`: rename a page with full reference update.
pub fn rename(
    wiki: &mut Wiki,
    old_name: &str,
    new_name: &str,
    write: bool,
) -> Result<(), RenameError> {
    let requested_id = PageId::from(old_name);
    let Some((old_id, old_rel_path)) = wiki.find(old_name) else {
        return Err(RenameError::SourceNotFound(requested_id));
    };
    let old_id = old_id.clone();
    let old_stem = old_rel_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(old_name)
        .to_owned();
    let new_path = wiki
        .abs_path(old_rel_path)
        .with_file_name(format!("{new_name}.md"));
    if wiki.find(new_name).is_some() || new_path.exists() {
        let path = wiki
            .find(new_name)
            .map(|(_, rel_path)| wiki.abs_path(rel_path))
            .unwrap_or(new_path);
        return Err(RenameError::TargetExists { path });
    }

    let plan = plan_rename(wiki, &old_id, &old_stem, new_name)?;

    plan.execute(
        wiki,
        EditPlanMode::from_write_flag(
            write,
            DryRunOutput::Summary {
                title: "Planned rename (dry-run):",
                moves_heading: "File moves",
                edits_heading: "Reference updates",
            },
        ),
    )?;

    Ok(())
}

fn plan_rename(
    wiki: &Wiki,
    old_id: &PageId,
    old_stem: &str,
    new_name: &str,
) -> Result<EditPlan, WikiError> {
    let mut plan = EditPlan::new();
    let config = wiki.config();
    let root = wiki.root();
    let mirror_paths = config.mirror_paths();

    let renamed_file = wiki.find(old_stem).map(|(_, rel_path)| {
        let old_path = root.path().join(rel_path);
        let new_path = old_path.with_file_name(format!("{new_name}.md"));
        (old_path, new_path)
    });
    if let Some((old_path, new_path)) = &renamed_file {
        plan.move_file(old_path.clone(), new_path.clone());
    }

    for (_, right) in &mirror_paths {
        let dir = root.path().join(right);
        for (old_path, new_path) in
            find_files_to_rename(root.path(), &dir, &config.ignore, old_stem, new_name)?
        {
            plan.move_file(old_path, new_path);
        }
    }

    let moved = renamed_file.map(|(from, to)| PageMove {
        page: old_id.clone(),
        from,
        to,
    });
    plan.add_scannable_edits(wiki, |file_path, source| {
        let mut file_edits = match &moved {
            Some(moved) => link_rewrite::retarget_page(wiki, file_path, moved)?,
            None => Vec::new(),
        };
        for (_, right) in &mirror_paths {
            let old_ref = format!("{right}/{old_stem}.md");
            let new_ref = format!("{right}/{new_name}.md");
            file_edits.extend(
                source
                    .match_indices(&old_ref)
                    .map(|(pos, _)| (TextSpan::Source(pos..pos + old_ref.len()), new_ref.clone())),
            );
        }
        Ok(file_edits)
    })?;

    Ok(plan)
}

fn find_files_to_rename(
    wiki_root: &std::path::Path,
    dir: &std::path::Path,
    ignore: &crate::config::IgnoreConfig,
    old_name: &str,
    new_name: &str,
) -> Result<Vec<(PathBuf, PathBuf)>, WikiError> {
    let mut moves = Vec::new();
    if !dir.is_dir() {
        return Ok(moves);
    }
    let target_filename = format!("{old_name}.md");
    for file in MarkdownFileSet::build_under(wiki_root, dir, ignore)?.files() {
        if file
            .path
            .file_name()
            .is_some_and(|name| name == target_filename.as_str())
        {
            moves.push((
                file.path.clone(),
                file.path.with_file_name(format!("{new_name}.md")),
            ));
        }
    }
    Ok(moves)
}
