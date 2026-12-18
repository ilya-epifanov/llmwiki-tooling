use crate::check::{self, Counts, Finding};
use crate::config::Severity;
use crate::error::WikiError;
use crate::link_index::LinkIndex;
use crate::wiki::Wiki;

/// Severity filter for lint output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeverityFilter {
    /// Show all non-off checks (default).
    All,
    /// Show only errors.
    ErrorOnly,
    /// Show only warnings.
    WarnOnly,
}

fn should_show(severity: Severity, filter: SeverityFilter) -> bool {
    match (severity, filter) {
        (Severity::Off, _) => false,
        (_, SeverityFilter::All) => true,
        (Severity::Error, SeverityFilter::ErrorOnly) => true,
        (Severity::Warn, SeverityFilter::WarnOnly) => true,
        _ => false,
    }
}

/// Run all lint checks and report their findings.
pub fn lint(wiki: &Wiki, filter: SeverityFilter) -> Result<Counts, WikiError> {
    Ok(check::report(run_checks(wiki, filter)?))
}

/// The findings of every check `filter` shows, each with the check's severity.
fn run_checks(
    wiki: &Wiki,
    filter: SeverityFilter,
) -> Result<Vec<(Severity, Vec<Finding>)>, WikiError> {
    let checks = &wiki.config().checks;
    let shown = |severity| should_show(severity, filter);
    let mut results = Vec::new();

    let needs_link_index = shown(checks.broken_links)
        || shown(checks.unmanaged_broken_links)
        || shown(checks.orphan_pages);
    if let Some(index) = needs_link_index
        .then(|| LinkIndex::build(wiki))
        .transpose()?
    {
        if shown(checks.broken_links) {
            results.push((
                checks.broken_links,
                check::links::broken_links(wiki, &index, true)?,
            ));
        }
        if shown(checks.unmanaged_broken_links) {
            results.push((
                checks.unmanaged_broken_links,
                check::links::broken_links(wiki, &index, false)?,
            ));
        }
        if shown(checks.orphan_pages) {
            results.push((
                checks.orphan_pages,
                check::links::orphan_pages(wiki, &index),
            ));
        }
    }

    if shown(checks.index_coverage)
        && let Some(index_path) = wiki.index_path()
    {
        if index_path.is_file() {
            results.push((
                checks.index_coverage,
                check::links::index_coverage(wiki, &index_path)?,
            ));
        } else {
            eprintln!(
                "warn: index file '{}' not found, skipping index coverage",
                index_path.display()
            );
        }
    }

    if shown(checks.bare_mentions) {
        results.push((checks.bare_mentions, check::links::bare_mentions(wiki)?));
    }
    if shown(checks.conflicting_definitions) {
        results.push((
            checks.conflicting_definitions,
            check::definitions::conflicting_definitions(wiki)?,
        ));
    }
    if shown(checks.unused_definitions) {
        results.push((
            checks.unused_definitions,
            check::definitions::unused_definitions(wiki)?,
        ));
    }

    if shown(checks.empty_rule_scope) {
        results.push((
            checks.empty_rule_scope,
            check::scope::empty_rule_scopes(wiki)?,
        ));
    }
    for rule in &wiki.config().rules {
        if shown(rule.severity()) {
            results.push((rule.severity(), check::rules::run_rule(wiki, rule)?));
        }
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::WikiConfig;
    use crate::wiki::WikiRoot;

    /// Findings of the checks a wiki with `files` runs, as `path: tag: message`.
    fn findings(files: &[(&str, &str)]) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        for (path, content) in files {
            let path = dir.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        let root = WikiRoot::from_path(dir.path().to_path_buf()).unwrap();
        let config = WikiConfig::load(root.path()).unwrap().unwrap();
        let wiki = Wiki::build(root, config).unwrap();
        let mut findings = run_checks(&wiki, SeverityFilter::All)
            .unwrap()
            .into_iter()
            .flat_map(|(_, findings)| findings)
            .map(|finding| {
                format!(
                    "{}: {}: {}",
                    finding.path.display(),
                    finding.tag,
                    finding.message
                )
            })
            .collect::<Vec<_>>();
        findings.sort();
        findings
    }

    const BASE: &str = "index = \"\"\n\n[checks]\norphan_pages = \"off\"\nbare_mentions = \"off\"\n\n[[directories]]\npath = \"topics\"\n";

    #[test]
    fn required_sections_reports_missing_headings() {
        let config = format!(
            "{BASE}\n[[rules]]\ncheck = \"required-sections\"\ndirs = [\"topics\"]\nsections = [\"See also\", \"Summary\"]\n"
        );
        assert_eq!(
            findings(&[
                ("wiki.toml", &config),
                ("topics/A.md", "# A\n\n## see also\n"),
            ]),
            ["topics/A.md: missing-section: is missing '## Summary'"]
        );
    }

    #[test]
    fn mirror_parity_reports_unpaired_files_on_both_sides() {
        let config = format!(
            "{BASE}\n[[rules]]\ncheck = \"mirror-parity\"\nleft = \"topics\"\nright = \"raw\"\n"
        );
        assert_eq!(
            findings(&[
                ("wiki.toml", &config),
                ("topics/A.md", "# A\n"),
                ("topics/B.md", "# B\n"),
                ("raw/B.md", "b\n"),
                ("raw/C.md", "c\n"),
            ]),
            [
                "raw/C.md: missing-mirror: has no topics/C.md",
                "topics/A.md: missing-mirror: has no raw/A.md",
            ]
        );
    }

    #[test]
    fn citation_pattern_reports_ids_missing_from_match_dir() {
        let config = format!(
            "{BASE}\n[[rules]]\ncheck = \"citation-pattern\"\nname = \"arxiv\"\ndirs = [\"topics\"]\npattern = 'arxiv\\.org/abs/(?P<id>\\d{{4}}\\.\\d{{4,5}})'\nmatch_in = \"papers\"\nmatch_mode = \"content\"\n"
        );
        assert_eq!(
            findings(&[
                ("wiki.toml", &config),
                (
                    "topics/A.md",
                    "# A\n\narxiv.org/abs/2401.00001 and arxiv.org/abs/2401.00002\n",
                ),
                ("papers/P.md", "Source: arxiv.org/abs/2401.00001\n"),
            ]),
            ["topics/A.md: arxiv: references '2401.00002' but no matching page in papers"]
        );
    }

    #[test]
    fn empty_rule_scope_reports_each_dirs_entry_that_matches_no_page() {
        // `topics/A` names a file, not a directory.
        let config = format!(
            "{BASE}\n[[rules]]\ncheck = \"required-sections\"\ndirs = [\"topics\", \"topics/A\"]\nsections = [\"Summary\"]\n"
        );
        assert_eq!(
            findings(&[
                ("wiki.toml", &config),
                ("topics/A.md", "# A\n\n## Summary\n"),
            ]),
            [
                "wiki.toml: empty-rule-scope: rule #1 (required-sections): dirs entry 'topics/A' matches no page"
            ]
        );
    }

    #[test]
    fn empty_rule_scope_reports_a_predicate_that_selects_no_page() {
        let config = format!(
            "{BASE}\n[[rules]]\ncheck = \"required-frontmatter\"\nwhen = \"status == deprecated\"\nfields = [\"replaced_by\"]\n\n[[rules]]\ncheck = \"required-frontmatter\"\nwhen = \"status == deprecated\"\nfields = [\"replaced_by\"]\nallow_empty_scope = true\n\n[[rules]]\ncheck = \"required-frontmatter\"\nwhen = \"status == deprecated\"\nfields = [\"replaced_by\"]\nseverity = \"off\"\n"
        );
        assert_eq!(
            findings(&[
                ("wiki.toml", &config),
                ("topics/A.md", "---\nstatus: current\n---\n# A\n"),
            ]),
            ["wiki.toml: empty-rule-scope: rule #1 (required-frontmatter) selects no page"]
        );
    }

    #[test]
    fn empty_rule_scope_names_the_reciprocal_link_side() {
        let config = format!(
            "{BASE}\n[[rules]]\ncheck = \"reciprocal-link\"\nname = \"refinement\"\nfrom = {{ dirs = [\"topics\"], field = \"refines\" }}\nto = {{ dirs = [\"requirements\"], field = \"area\" }}\n"
        );
        assert_eq!(
            findings(&[("wiki.toml", &config), ("topics/A.md", "# A\n"),]),
            [
                "wiki.toml: empty-rule-scope: rule #1 'refinement' 'to' side: dirs entry 'requirements' matches no page"
            ]
        );
    }

    /// A page with the same reference in prose, in code of every form, and in
    /// a link destination.
    const CODE_REFS_PAGE: &str = "# A\n\nSee src/a.rs and `src/b.rs` and [c](src/c.rs) and src/\nd.rs.\n\n~~~\nsrc/e.rs\n~~~\n\n    src/f.rs\n\n- item\n\n  ```\n  src/g.rs\n  ```\n";

    fn forbidden_code_refs(regions: &str) -> Vec<String> {
        let config = format!(
            "{BASE}\n[[rules]]\ncheck = \"forbidden-pattern\"\nname = \"code-ref\"\ndirs = [\"topics\"]\npattern = 'src/\\s?\\w+\\.rs'\n{regions}message = \"name the module instead\"\n"
        );
        findings(&[("wiki.toml", &config), ("topics/A.md", CODE_REFS_PAGE)])
    }

    #[test]
    fn forbidden_pattern_matches_prose_by_default_across_soft_breaks() {
        assert_eq!(
            forbidden_code_refs(""),
            [
                "topics/A.md: code-ref: \"src/ d.rs\": name the module instead",
                "topics/A.md: code-ref: \"src/a.rs\": name the module instead",
            ]
        );
    }

    #[test]
    fn forbidden_pattern_matches_only_the_named_regions() {
        assert_eq!(
            forbidden_code_refs("in = [\"inline-code\", \"code-block\"]\n"),
            [
                "topics/A.md: code-ref: \"src/b.rs\": name the module instead",
                "topics/A.md: code-ref: \"src/e.rs\": name the module instead",
                "topics/A.md: code-ref: \"src/f.rs\": name the module instead",
                "topics/A.md: code-ref: \"src/g.rs\": name the module instead",
            ]
        );
        assert_eq!(
            forbidden_code_refs("in = [\"link-destination\"]\n"),
            ["topics/A.md: code-ref: \"src/c.rs\": name the module instead"]
        );
    }

    #[test]
    fn citation_pattern_matches_the_whole_file_unless_regions_are_named() {
        let citation = |regions: &str| {
            let config = format!(
                "{BASE}\n[[rules]]\ncheck = \"citation-pattern\"\nname = \"arxiv\"\ndirs = [\"topics\"]\npattern = 'arxiv\\.org/abs/(?P<id>\\d{{4}}\\.\\d{{5}})'\nmatch_in = \"papers\"\n{regions}"
            );
            findings(&[
                ("wiki.toml", &config),
                (
                    "topics/A.md",
                    "# A\n\n[paper](https://arxiv.org/abs/2401.00001)\n\n```\narxiv.org/abs/2401.00002\n```\n",
                ),
            ])
        };
        assert_eq!(
            citation(""),
            [
                "topics/A.md: arxiv: references '2401.00001' but no matching page in papers",
                "topics/A.md: arxiv: references '2401.00002' but no matching page in papers",
            ]
        );
        assert_eq!(
            citation("in = [\"prose\", \"link-destination\"]\n"),
            ["topics/A.md: arxiv: references '2401.00001' but no matching page in papers"]
        );
    }

    #[test]
    fn empty_rule_scope_reports_an_empty_entry_and_an_empty_selection_together() {
        let config = format!(
            "{BASE}\n[[rules]]\ncheck = \"required-frontmatter\"\ndirs = [\"topics\", \"drafts\"]\nwhen = \"status == deprecated\"\nfields = [\"replaced_by\"]\n"
        );
        assert_eq!(
            findings(&[("wiki.toml", &config), ("topics/A.md", "# A\n")]),
            [
                "wiki.toml: empty-rule-scope: rule #1 (required-frontmatter) selects no page",
                "wiki.toml: empty-rule-scope: rule #1 (required-frontmatter): dirs entry 'drafts' matches no page",
            ]
        );
    }
}
