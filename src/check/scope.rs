//! Page selection by rule scope, and the `empty_rule_scope` check.

use std::path::{Path, PathBuf};

use crate::check::Finding;
use crate::config::{RulePredicate, Scope, WikiConfig};
use crate::error::WikiError;
use crate::frontmatter::Frontmatter;
use crate::page::PageId;
use crate::wiki::Wiki;

/// Rule findings about the configuration point at this file.
const CONFIG_FILE: &str = "wiki.toml";

/// A managed page a scope selects.
pub(crate) struct ScopedPage<'a> {
    pub(crate) id: &'a PageId,
    pub(crate) rel_path: &'a Path,
    pub(crate) file_path: PathBuf,
}

/// The managed pages `scope` selects.
pub(crate) fn select<'a>(wiki: &'a Wiki, scope: &Scope) -> Result<Vec<ScopedPage<'a>>, WikiError> {
    let mut pages = Vec::new();
    for (id, rel_path) in wiki.pages() {
        if !scope.dirs.is_empty() && !WikiConfig::matches_dirs(rel_path, &scope.dirs) {
            continue;
        }
        let file_path = wiki.abs_path(rel_path);
        if let Some(predicate) = &scope.when
            && !matches!(wiki.file(&file_path)?.frontmatter(), Ok(Some(fm)) if predicate_matches(predicate, fm))
        {
            continue;
        }
        pages.push(ScopedPage {
            id,
            rel_path,
            file_path,
        });
    }
    Ok(pages)
}

fn predicate_matches(predicate: &RulePredicate, fm: &Frontmatter) -> bool {
    fm.get_str_list(&predicate.field)
        .iter()
        .any(|value| *value == predicate.value)
}

/// Scopes of enabled rules that select no managed page, and `dirs` entries
/// that match none. A rule whose scope sets `allow_empty_scope` is skipped.
pub(crate) fn empty_rule_scopes(wiki: &Wiki) -> Result<Vec<Finding>, WikiError> {
    let mut findings = Vec::new();
    for (index, rule) in wiki.config().rules.iter().enumerate() {
        if rule.severity() == crate::config::Severity::Off {
            continue;
        }
        let rule_label = match rule.name() {
            Some(name) => format!("rule #{} '{name}'", index + 1),
            None => format!("rule #{} ({})", index + 1, rule.check_name()),
        };
        for (side, scope) in rule.scopes() {
            if scope.allow_empty {
                continue;
            }
            let label = match side {
                Some(side) => format!("{rule_label} '{side}' side"),
                None => rule_label.clone(),
            };
            let empty_dirs = scope
                .dirs
                .iter()
                .filter(|dir| {
                    !wiki
                        .pages()
                        .values()
                        .any(|path| WikiConfig::matches_dirs(path, std::slice::from_ref(dir)))
                })
                .collect::<Vec<_>>();
            for dir in &empty_dirs {
                findings.push(Finding::new(
                    CONFIG_FILE,
                    "empty-rule-scope",
                    format!("{label}: dirs entry '{dir}' matches no page"),
                ));
            }
            // When every entry is empty, the entries already say so.
            let some_dir_matches = scope.dirs.is_empty() || empty_dirs.len() < scope.dirs.len();
            if some_dir_matches && select(wiki, scope)?.is_empty() {
                findings.push(Finding::new(
                    CONFIG_FILE,
                    "empty-rule-scope",
                    format!("{label} selects no page"),
                ));
            }
        }
    }
    Ok(findings)
}
