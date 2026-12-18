use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_llmwiki-tool"))
}

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(bin())
        .arg("--root")
        .arg(root)
        .args(args)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn write_repo_wide_fixture(root: &Path) {
    std::fs::create_dir(root.join("topics")).unwrap();
    std::fs::create_dir(root.join("resources")).unwrap();
    std::fs::create_dir(root.join("drafts")).unwrap();
    std::fs::write(
        root.join("wiki.toml"),
        r#"index = "index.md"
verbatim = ["drafts/"]

[[directories]]
path = "topics"

[[directories]]
path = "resources"
"#,
    )
    .unwrap();
    std::fs::write(root.join("index.md"), "# Index\n").unwrap();
    std::fs::write(
        root.join("topics/Example Concept.md"),
        "# Example Concept\n",
    )
    .unwrap();
    std::fs::write(
        root.join("resources/Example Resource.md"),
        "# Example Resource\n",
    )
    .unwrap();
    std::fs::write(
        root.join("overview.md"),
        "Example Resource references [[Example Concept]] and [[Missing Page]].\n",
    )
    .unwrap();
    std::fs::write(
        root.join("drafts/ignored.md"),
        "Example Resource [[Missing Page]]\n",
    )
    .unwrap();
}

#[test]
fn repo_wide_commands_scan_loose_notes_and_skip_verbatim() {
    let dir = tempfile::tempdir().unwrap();
    write_repo_wide_fixture(dir.path());

    let refs = run(dir.path(), &["refs", "to", "Example Concept"]);
    assert!(refs.status.success(), "{}", text(&refs.stderr));
    let stdout = text(&refs.stdout);
    assert!(
        stdout.contains("overview.md -> Example Concept"),
        "{stdout}"
    );
    assert!(!stdout.contains("drafts/ignored.md"), "{stdout}");

    let broken = run(dir.path(), &["links", "broken"]);
    assert_eq!(broken.status.code(), Some(2), "{}", text(&broken.stderr));
    let stdout = text(&broken.stdout);
    assert!(stdout.contains("overview.md"), "{stdout}");
    assert!(!stdout.contains("drafts/ignored.md"), "{stdout}");

    let check = run(dir.path(), &["links", "check"]);
    assert_eq!(check.status.code(), Some(2), "{}", text(&check.stderr));
    let stdout = text(&check.stdout);
    assert!(
        stdout.contains(
            "overview.md:1:1: error[bare-mention]: \"Example Resource\" should link to Example Resource"
        ),
        "{stdout}"
    );
    assert!(!stdout.contains("drafts/ignored.md"), "{stdout}");

    let rename = run(
        dir.path(),
        &["rename", "Example Concept", "Renamed Concept"],
    );
    assert!(rename.status.success(), "{}", text(&rename.stderr));
    let stdout = text(&rename.stdout);
    assert!(stdout.contains("--- overview.md"), "{stdout}");
    assert!(stdout.contains("[[Renamed Concept]]"), "{stdout}");
    assert!(!stdout.contains("drafts/ignored.md"), "{stdout}");
}

#[test]
fn rename_collapses_alias_when_alias_matches_new_name() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("topics")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        r#"index = "index.md"

[[directories]]
path = "topics"
"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("topics/old-topic.md"), "# Old Topic\n").unwrap();
    std::fs::write(
        dir.path().join("index.md"),
        "See [[old-topic|New Topic]].\n",
    )
    .unwrap();

    let output = run(dir.path(), &["rename", "old-topic", "New Topic"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert!(stdout.contains("+See [[New Topic]]."), "{stdout}");
    assert!(!stdout.contains("[[New Topic|New Topic]]"), "{stdout}");
}

#[test]
fn rename_updates_relative_markdown_links() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("topics")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        r#"index = ""

[[directories]]
path = "topics"
"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("topics/old-topic.md"), "# Topic\n").unwrap();
    std::fs::write(
        dir.path().join("overview.md"),
        "See [topic](topics/old-topic.md).\n",
    )
    .unwrap();

    let output = run(dir.path(), &["rename", "old-topic", "new-topic", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(!dir.path().join("topics/old-topic.md").exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("overview.md")).unwrap(),
        "See [topic](topics/new-topic.md).\n"
    );
}

#[test]
fn managed_obsidian_aliases_and_unmanaged_markdown_paths_are_link_targets() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("topics")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        r#"index = "index.md"

[[directories]]
path = "topics"
"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("index.md"), "[[Short Name]]\n").unwrap();
    std::fs::write(
        dir.path().join("topics/Canonical Page.md"),
        "---\naliases: [Short Name]\n---\n\n# Canonical Page\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("loose-note.md"), "# Loose\n").unwrap();
    std::fs::write(
        dir.path().join("overview.md"),
        "See [[Short Name]] and [loose note](loose-note.md).\n",
    )
    .unwrap();

    let broken = run(dir.path(), &["links", "broken"]);
    assert!(broken.status.success(), "{}", text(&broken.stdout));

    let refs = run(dir.path(), &["refs", "to", "Canonical Page"]);
    assert!(refs.status.success(), "{}", text(&refs.stderr));
    assert!(text(&refs.stdout).contains("overview.md -> Canonical Page"));

    let refs = run(dir.path(), &["refs", "to", "Short Name"]);
    assert!(refs.status.success(), "{}", text(&refs.stderr));
    assert!(text(&refs.stdout).contains("overview.md -> Short Name"));

    let orphans = run(dir.path(), &["links", "orphans"]);
    assert!(orphans.status.success(), "{}", text(&orphans.stderr));
    assert!(!text(&orphans.stdout).contains("Canonical Page.md"));
}

#[test]
fn markdown_links_are_first_class_graph_edges() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("topics")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        "index = \"\"\n\n[[directories]]\npath = \"topics\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("topics/Target Page.md"),
        "# Target Page\n\n## Key Findings\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("overview.md"),
        "See [Target Page](topics/Target%20Page.md#key-findings) and [reference][Target Page].\n\n[Target Page]: topics/Target%20Page.md\n",
    )
    .unwrap();

    let broken = run(dir.path(), &["links", "broken"]);
    assert!(broken.status.success(), "{}", text(&broken.stdout));

    let refs = run(dir.path(), &["refs", "to", "Target Page"]);
    assert!(refs.status.success(), "{}", text(&refs.stderr));
    assert!(text(&refs.stdout).contains("overview.md -> Target Page"));

    let orphans = run(dir.path(), &["links", "orphans"]);
    assert!(!text(&orphans.stdout).contains("Target Page.md"));

    let check = run(dir.path(), &["links", "check"]);
    assert!(check.status.success(), "{}", text(&check.stderr));
    assert!(text(&check.stdout).is_empty(), "{}", text(&check.stdout));
}

#[test]
fn lint_allows_unmanaged_path_to_share_a_managed_page_name() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("wiki/papers")).unwrap();
    std::fs::create_dir_all(dir.path().join("raw/papers")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        r#"index = ""

[checks]
orphan_pages = "off"
index_coverage = "off"

[[directories]]
path = "wiki/papers"
"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("wiki/papers/Target.md"),
        "# Target\n\n## Managed details\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("raw/papers/Target.md"),
        "# Raw target\n\n## Raw details\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("overview.md"),
        "See [[Target#Managed details]] and [raw](raw/papers/Target.md#raw-details).\n",
    )
    .unwrap();

    let lint = run(dir.path(), &["lint"]);
    assert!(lint.status.success(), "{}", text(&lint.stderr));
}

#[test]
fn external_markdown_urls_are_not_wiki_edges() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("wiki.toml"), "index = \"\"\n").unwrap();
    std::fs::write(
        dir.path().join("overview.md"),
        "See [remote](https://example.com/readme.md).\n",
    )
    .unwrap();

    let broken = run(dir.path(), &["links", "broken"]);
    assert!(broken.status.success(), "{}", text(&broken.stdout));
    assert!(text(&broken.stdout).is_empty(), "{}", text(&broken.stdout));
}

#[test]
fn same_page_obsidian_heading_links_resolve() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("topics")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        "index = \"\"\n\n[[directories]]\npath = \"topics\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("topics/Target.md"),
        "# Target\n\nSee [[#Here]].\n\n## Here\n",
    )
    .unwrap();

    let broken = run(dir.path(), &["links", "broken"]);
    assert!(broken.status.success(), "{}", text(&broken.stdout));
    assert!(text(&broken.stdout).is_empty(), "{}", text(&broken.stdout));
}

#[test]
fn links_format_uses_reference_style_threshold_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("topics")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        "index = \"\"\n\n[linking]\nlink_style = \"markdown\"\nreference_style_threshold = 2\n\n[[directories]]\npath = \"topics\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("topics/Target Page.md"),
        "# Target Page\n\n## Key Findings\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("overview.md"),
        "See [[Target Page]] and [[Target Page#Key Findings|details]].\n",
    )
    .unwrap();

    let output = run(dir.path(), &["links", "format", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("overview.md")).unwrap(),
        "See [Target Page] and [details][Target Page#Key Findings].\n\n[Target Page]: topics/Target%20Page.md\n[Target Page#Key Findings]: topics/Target%20Page.md#key-findings\n"
    );

    let second = run(dir.path(), &["links", "format", "--write"]);
    assert!(second.status.success(), "{}", text(&second.stderr));
    assert!(text(&second.stderr).contains("no links to format"));
}

#[test]
fn links_fix_uses_configured_reference_style() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("topics")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        "index = \"\"\n\n[linking]\nlink_style = \"markdown\"\nreference_style_threshold = 1\n\n[[directories]]\npath = \"topics\"\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("topics/Target Page.md"), "# Target Page\n").unwrap();
    std::fs::write(dir.path().join("overview.md"), "Read Target Page.\n").unwrap();

    let output = run(dir.path(), &["links", "fix", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("overview.md")).unwrap(),
        "Read [Target Page].\n\n[Target Page]: topics/Target%20Page.md\n"
    );
}

#[test]
fn links_format_converts_to_obsidian_without_touching_images() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("topics")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        "index = \"\"\n\n[linking]\nlink_style = \"obsidian\"\n\n[[directories]]\npath = \"topics\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("topics/Target.md"),
        "# Target\n\n## Key Findings\n\nDetail ^evidence\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("overview.md"),
        "See [details][Target#Key Findings] and [evidence](topics/Target.md#^evidence).\n\n![diagram][asset]\n\n[Target#Key Findings]: topics/Target.md#key-findings\n[asset]: diagram.png\n",
    )
    .unwrap();

    let output = run(dir.path(), &["links", "format", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("overview.md")).unwrap(),
        "See [[Target#Key Findings|details]] and [[Target#^evidence|evidence]].\n\n![diagram][asset]\n\n[asset]: diagram.png\n"
    );
}

#[test]
fn links_format_preserves_path_only_unmanaged_targets() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("raw/papers")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        "index = \"\"\n\n[linking]\nlink_style = \"obsidian\"\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("raw/papers/Source.md"), "# Source\n").unwrap();
    let original = "See [raw](raw/papers/Source.md).\n";
    std::fs::write(dir.path().join("overview.md"), original).unwrap();

    let output = run(dir.path(), &["links", "format", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("overview.md")).unwrap(),
        original
    );
}

#[test]
fn links_format_preserves_duplicate_heading_identity() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("topics")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        "index = \"\"\n\n[linking]\nlink_style = \"obsidian\"\n\n[[directories]]\npath = \"topics\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("topics/Target.md"),
        "# Target\n\n## Repeated\n\n## Repeated\n",
    )
    .unwrap();
    let original =
        "See [first](topics/Target.md#repeated) and [second](topics/Target.md#repeated-1).\n";
    std::fs::write(dir.path().join("overview.md"), original).unwrap();

    let output = run(dir.path(), &["links", "format", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("overview.md")).unwrap(),
        "See [[Target#Repeated|first]] and [second](topics/Target.md#repeated-1).\n"
    );
}

#[test]
fn rename_updates_encoded_and_multiline_markdown_destinations() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("topics")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        "index = \"\"\n\n[[directories]]\npath = \"topics\"\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("topics/Old Name.md"), "# Old Name\n").unwrap();
    std::fs::write(
        dir.path().join("overview.md"),
        "See [inline](topics/Old%20Name.md) and [reference].\n\n[reference]:\n  topics/Old%20Name.md\n",
    )
    .unwrap();

    let output = run(dir.path(), &["rename", "Old Name", "New Name", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("overview.md")).unwrap(),
        "See [inline](topics/New%20Name.md) and [reference].\n\n[reference]:\n  topics/New%20Name.md\n"
    );
}

#[test]
fn links_format_dry_run_handles_multiline_reference_definitions() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("topics")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        "index = \"\"\n\n[linking]\nlink_style = \"obsidian\"\n\n[[directories]]\npath = \"topics\"\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("topics/Target.md"), "# Target\n").unwrap();
    std::fs::write(
        dir.path().join("overview.md"),
        "See [Target].\n\n[Target]:\n  topics/Target.md\n",
    )
    .unwrap();

    let output = run(dir.path(), &["links", "format"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains("[[Target]]"));
}

#[test]
fn sections_rename_updates_markdown_heading_fragments() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("topics")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        "index = \"\"\n\n[[directories]]\npath = \"topics\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("topics/Target.md"),
        "# Target\n\n## Key Findings\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("overview.md"),
        "See [inline](topics/Target.md#key-findings) and [reference][Target].\n\n[Target]: topics/Target.md#key-findings\n",
    )
    .unwrap();

    let output = run(
        dir.path(),
        &[
            "sections",
            "rename",
            "Key Findings",
            "Main Results",
            "--write",
        ],
    );
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("overview.md")).unwrap(),
        "See [inline](topics/Target.md#main-results) and [reference][Target].\n\n[Target]: topics/Target.md#main-results\n"
    );
}

#[test]
fn unmanaged_broken_links_warn_without_failing_lint() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("topics")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        r#"index = ""

[checks]
orphan_pages = "off"
index_coverage = "off"

[[directories]]
path = "topics"
"#,
    )
    .unwrap();
    std::fs::write(dir.path().join("topics/Managed.md"), "# Managed\n").unwrap();
    std::fs::write(dir.path().join("loose.md"), "See [[Missing Page]].\n").unwrap();

    let output = run(dir.path(), &["lint"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert!(
        stdout.contains("loose.md:1:5: warn[unmanaged-broken-link]: [[Missing Page]]"),
        "{stdout}"
    );
    assert!(text(&output.stderr).contains("1 warning(s)"));
}

#[test]
fn conditional_rules_apply_by_frontmatter_predicate() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("items")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        r#"index = ""

[checks]
broken_links = "off"
orphan_pages = "off"
index_coverage = "off"

[[directories]]
path = "items"

[[rules]]
check = "required-frontmatter"
when = "type == concept"
fields = ["owner"]
"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("items/Concept.md"),
        "---\ntype: concept\n---\n\n# Concept\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("items/Resource.md"),
        "---\ntype: resource\n---\n\n# Resource\n",
    )
    .unwrap();

    let output = run(dir.path(), &["lint"]);
    assert_eq!(output.status.code(), Some(2));
    let stdout = text(&output.stdout);
    assert!(
        stdout.contains("items/Concept.md: error[missing-frontmatter]: is missing 'owner'"),
        "{stdout}"
    );
    assert!(!stdout.contains("items/Resource.md"), "{stdout}");
}

#[test]
fn move_rebases_relative_markdown_links() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("topics")).unwrap();
    std::fs::create_dir(dir.path().join("references")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        r#"index = ""

[[directories]]
path = "topics"
"#,
    )
    .unwrap();
    std::fs::write(
        dir.path().join("topics/Topic.md"),
        "See [source](../references/source.md).\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("references/source.md"), "# Source\n").unwrap();
    std::fs::write(
        dir.path().join("overview.md"),
        "See [topic](topics/Topic.md) and [again][topic].\n\n[topic]: topics/Topic.md\n",
    )
    .unwrap();

    let dry_run = run(dir.path(), &["move", "Topic", "archive/topics"]);
    assert!(dry_run.status.success(), "{}", text(&dry_run.stderr));
    let stdout = text(&dry_run.stdout);
    assert!(
        stdout.contains("topics/Topic.md -> archive/topics/Topic.md"),
        "{stdout}"
    );
    assert!(
        stdout.contains("+See [topic](archive/topics/Topic.md) and [again][topic]."),
        "{stdout}"
    );
    assert!(
        stdout.contains("+[topic]: archive/topics/Topic.md"),
        "{stdout}"
    );
    assert!(
        stdout.contains("+See [source](../../references/source.md)."),
        "{stdout}"
    );

    let output = run(dir.path(), &["move", "Topic", "archive/topics", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(!dir.path().join("topics/Topic.md").exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("archive/topics/Topic.md")).unwrap(),
        "See [source](../../references/source.md).\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("overview.md")).unwrap(),
        "See [topic](archive/topics/Topic.md) and [again][topic].\n\n[topic]: archive/topics/Topic.md\n"
    );
}

#[test]
fn frontmatter_set_creates_block_and_missing_get_fails() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("wiki.toml"), "index = \"\"\n").unwrap();
    std::fs::write(dir.path().join("note.md"), "# Note\n").unwrap();

    let no_frontmatter = run(dir.path(), &["frontmatter", "get", "note.md", "owner"]);
    assert!(!no_frontmatter.status.success());
    assert!(text(&no_frontmatter.stderr).contains("no frontmatter"));

    let set = run(
        dir.path(),
        &["frontmatter", "set", "note.md", "owner", "alice"],
    );
    assert!(set.status.success(), "{}", text(&set.stderr));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("note.md")).unwrap(),
        "---\nowner: alice\n---\n\n# Note\n"
    );

    let get = run(dir.path(), &["frontmatter", "get", "note.md", "owner"]);
    assert!(get.status.success(), "{}", text(&get.stderr));
    assert_eq!(text(&get.stdout).trim(), "\"alice\"");

    let missing = run(dir.path(), &["frontmatter", "get", "note.md", "missing"]);
    assert!(!missing.status.success());
    assert!(text(&missing.stderr).contains("field 'missing' not found"));
}

#[test]
fn version_flag_prints_package_version() {
    let output = Command::new(bin()).arg("--version").output().unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains(env!("CARGO_PKG_VERSION")));
}

/// Wiki with `concepts/named-environment.md` (aliased by `alias`) and
/// `concepts/GRPO.md`, configured by `toml`.
fn write_alias_fixture(root: &Path, toml: &str, alias: &str) {
    std::fs::create_dir(root.join("concepts")).unwrap();
    std::fs::write(root.join("wiki.toml"), toml).unwrap();
    std::fs::write(
        root.join("concepts/named-environment.md"),
        format!("---\naliases: [{alias}]\n---\n# Named environment\n"),
    )
    .unwrap();
    std::fs::write(root.join("concepts/GRPO.md"), "# GRPO\n").unwrap();
}

#[test]
fn links_fix_matches_aliases_and_keeps_mention_text() {
    let dir = tempfile::tempdir().unwrap();
    write_alias_fixture(
        dir.path(),
        "index = \"\"\n\n[linking]\nlink_style = \"markdown\"\n\n[[directories]]\npath = \"concepts\"\n",
        "named environment",
    );
    std::fs::write(
        dir.path().join("overview.md"),
        "Named environment isolates state. We train with grpo in a named environment.\n",
    )
    .unwrap();

    let check = run(dir.path(), &["links", "check"]);
    assert!(
        text(&check.stdout).contains(
            "overview.md:1:1: error[bare-mention]: \"Named environment\" should link to named-environment"
        ),
        "{}",
        text(&check.stdout)
    );

    let output = run(dir.path(), &["links", "fix", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("overview.md")).unwrap(),
        "[Named environment](concepts/named-environment.md) isolates state. We train with [grpo](concepts/GRPO.md) in a [named environment](concepts/named-environment.md).\n"
    );
}

#[test]
fn links_fix_obsidian_keeps_mention_text_as_alias() {
    let dir = tempfile::tempdir().unwrap();
    write_alias_fixture(
        dir.path(),
        "index = \"\"\n\n[[directories]]\npath = \"concepts\"\n",
        "named environment",
    );
    std::fs::write(
        dir.path().join("overview.md"),
        "Named environment uses GRPO.\n",
    )
    .unwrap();

    let output = run(dir.path(), &["links", "fix", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("overview.md")).unwrap(),
        "[[named-environment|Named environment]] uses [[GRPO]].\n"
    );
}

#[test]
fn links_exclude_applies_to_aliases() {
    let dir = tempfile::tempdir().unwrap();
    write_alias_fixture(
        dir.path(),
        "index = \"\"\n\n[linking]\nexclude = [\"env\"]\n\n[[directories]]\npath = \"concepts\"\n",
        "env",
    );
    std::fs::write(dir.path().join("overview.md"), "Set the env first.\n").unwrap();

    let output = run(dir.path(), &["links", "check"]);
    assert!(
        !text(&output.stdout).contains("bare mention"),
        "{}",
        text(&output.stdout)
    );
}

#[test]
fn links_fix_replaces_unresolved_bracketed_mention() {
    let dir = tempfile::tempdir().unwrap();
    write_alias_fixture(
        dir.path(),
        "index = \"\"\n\n[linking]\nlink_style = \"markdown\"\n\n[[directories]]\npath = \"concepts\"\n",
        "named environment",
    );
    std::fs::write(
        dir.path().join("overview.md"),
        "Typed [named environment] and [GRPO][] by hand, unlike [N/A].\n",
    )
    .unwrap();

    let output = run(dir.path(), &["links", "fix", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("overview.md")).unwrap(),
        "Typed [named environment](concepts/named-environment.md) and [GRPO](concepts/GRPO.md) by hand, unlike [N/A].\n"
    );
}

/// Markdown wiki using shortcut references for every link, with
/// `docs/concepts/compute-job.md` (aliases `compute job`, `compute jobs`) and
/// `docs/concepts/compute-job-lease.md` (alias `compute job lease`).
fn write_shortcut_fixture(root: &Path) {
    std::fs::create_dir_all(root.join("docs/concepts")).unwrap();
    std::fs::create_dir_all(root.join("docs/architecture")).unwrap();
    std::fs::write(
        root.join("wiki.toml"),
        "index = \"\"\n\n[linking]\nlink_style = \"markdown\"\nreference_style_threshold = 1\nreference_style = \"shortcut\"\n\n[[directories]]\npath = \"docs\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("docs/concepts/compute-job.md"),
        "---\naliases: [compute job, compute jobs]\n---\n# Compute job\n",
    )
    .unwrap();
    std::fs::write(
        root.join("docs/concepts/compute-job-lease.md"),
        "---\naliases: [compute job lease]\n---\n# Compute job lease\n",
    )
    .unwrap();
}

#[test]
fn links_fix_writes_shortcut_references() {
    let dir = tempfile::tempdir().unwrap();
    write_shortcut_fixture(dir.path());
    let page = dir.path().join("docs/architecture/jobs.md");
    std::fs::write(
        &page,
        "A compute job holds a compute job lease. Compute jobs end in a final state.\nSome compute job(s) run.\nCompute job: a unit of work.\n",
    )
    .unwrap();

    let output = run(dir.path(), &["links", "fix", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(&page).unwrap(),
        "A [compute job] holds a [compute job lease]. [Compute jobs] end in a final state.\nSome [compute job][](s) run.\n[Compute job][]: a unit of work.\n\n[compute job]: ../concepts/compute-job.md\n[compute job lease]: ../concepts/compute-job-lease.md\n[compute jobs]: ../concepts/compute-job.md\n"
    );

    let format = run(dir.path(), &["links", "format"]);
    assert!(
        text(&format.stderr).contains("no links to format"),
        "{}",
        text(&format.stderr)
    );
}

#[test]
fn links_format_converts_to_shortcut_references() {
    let dir = tempfile::tempdir().unwrap();
    write_shortcut_fixture(dir.path());
    let page = dir.path().join("docs/architecture/jobs.md");
    std::fs::write(
        &page,
        "See [compute job](../concepts/compute-job.md), [compute job][compute-job] and [the job](../concepts/compute-job.md).\n\n[compute-job]: ../concepts/compute-job.md\n",
    )
    .unwrap();

    let output = run(dir.path(), &["links", "format", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(&page).unwrap(),
        "See [compute job], [compute job] and [the job][compute job].\n\n[compute job]: ../concepts/compute-job.md\n"
    );
}

#[test]
fn links_fix_keeps_full_form_when_label_points_elsewhere() {
    let dir = tempfile::tempdir().unwrap();
    write_shortcut_fixture(dir.path());
    let page = dir.path().join("docs/architecture/jobs.md");
    std::fs::write(
        &page,
        "Uses compute job.\n\n[compute job]: ../concepts/compute-job-lease.md\n",
    )
    .unwrap();

    let output = run(dir.path(), &["links", "fix", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(&page).unwrap(),
        "Uses [compute job][compute-job].\n\n[compute job]: ../concepts/compute-job-lease.md\n\n[compute-job]: ../concepts/compute-job.md\n"
    );
}

#[test]
fn lint_reports_conflicting_and_unused_definitions() {
    let dir = tempfile::tempdir().unwrap();
    write_shortcut_fixture(dir.path());
    std::fs::write(
        dir.path().join("docs/architecture/jobs.md"),
        "See [compute job], [paper] and [compute job lease].\n\n[compute job]: ../concepts/compute-job-lease.md\n[compute job lease]: ../concepts/compute-job-lease.md#compute-job-lease\n[paper]: https://example.org\n[old]: ../concepts/compute-job.md\n",
    )
    .unwrap();

    let output = run(dir.path(), &["lint"]);
    let stdout = text(&output.stdout);
    assert_eq!(output.status.code(), Some(2), "{stdout}");
    assert!(
        stdout.contains("docs/architecture/jobs.md:3:1: error[conflicting-definition]: [compute job]: ../concepts/compute-job-lease.md"),
        "{stdout}"
    );
    assert!(
        stdout.contains("docs/architecture/jobs.md:6:1: warn[unused-definition]: [old]: ../concepts/compute-job.md"),
        "{stdout}"
    );
    assert_eq!(
        stdout.matches("conflicting-definition").count(),
        1,
        "{stdout}"
    );
    assert_eq!(stdout.matches("unused-definition").count(), 1, "{stdout}");
}

/// Markdown wiki with frontmatter links: `docs/deployment/DEP-1.md` refines
/// `JOB-2` and lists `JOB-3` in a single-quoted value; `JOB-2` links back.
fn write_frontmatter_links_fixture(root: &Path) {
    std::fs::create_dir_all(root.join("docs/deployment")).unwrap();
    std::fs::create_dir_all(root.join("docs/requirements")).unwrap();
    std::fs::write(
        root.join("wiki.toml"),
        "index = \"\"\n\n[linking]\nlink_style = \"markdown\"\nreference_style_threshold = 1\n\n[[directories]]\npath = \"docs\"\n",
    )
    .unwrap();
    std::fs::write(
        root.join("docs/deployment/DEP-1.md"),
        "---\nrefines: \"[JOB-2](../requirements/JOB-2.md)\"\nalso: '[[JOB-3]]'\n# old: \"[[Gone]]\"\n---\n# DEP-1\n",
    )
    .unwrap();
    std::fs::write(
        root.join("docs/requirements/JOB-2.md"),
        "---\narea:\n  - \"[DEP-1](../deployment/DEP-1.md)\"\n---\n# JOB-2\n",
    )
    .unwrap();
    std::fs::write(root.join("docs/requirements/JOB-3.md"), "# JOB-3\n").unwrap();
}

#[test]
fn lint_counts_and_checks_frontmatter_links() {
    let dir = tempfile::tempdir().unwrap();
    write_frontmatter_links_fixture(dir.path());
    let clean = run(dir.path(), &["lint"]);
    assert!(clean.status.success(), "{}", text(&clean.stderr));

    std::fs::write(
        dir.path().join("docs/requirements/JOB-3.md"),
        "---\nsee: \"[[Missing]]\"\n---\n# JOB-3\n",
    )
    .unwrap();
    let broken = run(dir.path(), &["lint"]);
    assert!(
        text(&broken.stdout)
            .contains("docs/requirements/JOB-3.md:2:6: error[broken-link]: [[Missing]]"),
        "{}",
        text(&broken.stdout)
    );
}

#[test]
fn rename_and_move_rewrite_frontmatter_links_as_yaml() {
    let dir = tempfile::tempdir().unwrap();
    write_frontmatter_links_fixture(dir.path());
    let dep = dir.path().join("docs/deployment/DEP-1.md");

    let rename = run(dir.path(), &["rename", "JOB-3", "Bob's job", "--write"]);
    assert!(rename.status.success(), "{}", text(&rename.stderr));
    assert!(
        std::fs::read_to_string(&dep)
            .unwrap()
            .contains("also: '[[Bob''s job]]'\n"),
        "{}",
        std::fs::read_to_string(&dep).unwrap()
    );

    let rename = run(
        dir.path(),
        &["rename", "Bob's job", "Say \"hi\"", "--write"],
    );
    assert!(rename.status.success(), "{}", text(&rename.stderr));
    assert!(
        std::fs::read_to_string(&dep)
            .unwrap()
            .contains("also: '[[Say \"hi\"]]'\n")
    );

    std::fs::create_dir(dir.path().join("docs/deploy2")).unwrap();
    let moved = run(dir.path(), &["move", "DEP-1", "docs/deploy2", "--write"]);
    assert!(moved.status.success(), "{}", text(&moved.stderr));
    assert!(
        std::fs::read_to_string(dir.path().join("docs/requirements/JOB-2.md"))
            .unwrap()
            .contains("  - \"[DEP-1](../deploy2/DEP-1.md)\"\n")
    );

    let lint = run(dir.path(), &["lint"]);
    assert!(lint.status.success(), "{}", text(&lint.stderr));
}

#[test]
fn links_format_keeps_frontmatter_links_inline() {
    let dir = tempfile::tempdir().unwrap();
    write_frontmatter_links_fixture(dir.path());
    let output = run(dir.path(), &["links", "format", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("docs/deployment/DEP-1.md")).unwrap(),
        "---\nrefines: \"[JOB-2](../requirements/JOB-2.md)\"\nalso: '[JOB-3](../requirements/JOB-3.md)'\n# old: \"[[Gone]]\"\n---\n# DEP-1\n"
    );
}

#[test]
fn lint_reciprocal_link_rule() {
    let dir = tempfile::tempdir().unwrap();
    for sub in ["deployment", "requirements", "other"] {
        std::fs::create_dir_all(dir.path().join("docs").join(sub)).unwrap();
    }
    std::fs::write(
        dir.path().join("wiki.toml"),
        r#"index = ""

[checks]
orphan_pages = "off"

[[directories]]
path = "docs"

[[rules]]
check = "reciprocal-link"
name = "refinement"
from = { dirs = ["docs/deployment"], field = "refines", count = 1 }
to = { dirs = ["docs/requirements"], field = "area" }
"#,
    )
    .unwrap();
    let pages = [
        ("deployment/DEP-1.md", "---\nrefines: \"[[JOB-2]]\"\n---\n"),
        ("deployment/DEP-2.md", "---\nrefines: \"[[JOB-2]]\"\n---\n"),
        ("deployment/DEP-3.md", "# DEP-3\n"),
        ("deployment/DEP-4.md", "---\nrefines: [[JOB-3]]\n---\n"),
        (
            "deployment/DEP-5.md",
            "---\nrefines: \"[[Elsewhere]]\"\n---\n",
        ),
        (
            "deployment/DEP-6.md",
            "---\nrefines: [\"[[JOB-3]]\", \"[[JOB-2]]\"]\n---\n",
        ),
        ("deployment/DEP-9.md", "---\nrefines: \"[[JOB-3]]\"\n---\n"),
        (
            "requirements/JOB-2.md",
            "---\narea: [\"[[DEP-1]]\", \"[[DEP-9]]\", \"[[Elsewhere]]\", \"[[DEP-6]]\"]\n---\n",
        ),
        ("requirements/JOB-3.md", "---\narea: \"[[DEP-6]]\"\n---\n"),
        ("other/Elsewhere.md", "# Elsewhere\n"),
    ];
    for (path, content) in pages {
        std::fs::write(dir.path().join("docs").join(path), content).unwrap();
    }

    let output = run(dir.path(), &["lint"]);
    assert_eq!(output.status.code(), Some(2));
    let findings = text(&output.stdout)
        .lines()
        .filter(|line| line.contains("error[refinement]"))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    assert_eq!(
        findings,
        [
            "docs/deployment/DEP-3.md: error[refinement]: 'refines' has 0 links (expected 1)",
            "docs/deployment/DEP-4.md: error[refinement]: 'refines' must be text or a list of text; quote links, as in \"[[Page]]\"",
            "docs/deployment/DEP-5.md: error[refinement]: 'refines' links Elsewhere, which is outside the rule's 'to' pages",
            "docs/deployment/DEP-6.md: error[refinement]: 'refines' has 2 links (expected 1)",
            "docs/requirements/JOB-2.md: error[refinement]: 'area' does not link DEP-2, whose 'refines' links it",
            "docs/requirements/JOB-2.md: error[refinement]: 'area' links DEP-9, whose 'refines' does not link back",
            "docs/requirements/JOB-3.md: error[refinement]: 'area' does not link DEP-9, whose 'refines' links it",
        ]
    );
}

#[test]
fn rename_rewrites_links_in_multiline_frontmatter_values() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("docs")).unwrap();
    std::fs::write(
        dir.path().join("wiki.toml"),
        "index = \"\"\n\n[checks]\norphan_pages = \"off\"\n\n[[directories]]\npath = \"docs\"\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("docs/JOB-2.md"), "# JOB-2\n").unwrap();
    let page = dir.path().join("docs/DEP-1.md");
    std::fs::write(
        &page,
        "---\nfolded: \"see [[JOB-2]]\n  and \\u00e9 [[JOB-2]]\"\nblock: |\n  first [[JOB-2]]\n  second\nplain: one\n  [[JOB-2]]\nnext: kept\n---\n# DEP-1\n",
    )
    .unwrap();

    let check = run(dir.path(), &["lint"]);
    assert!(check.status.success(), "{}", text(&check.stderr));

    let output = run(dir.path(), &["rename", "JOB-2", "JOB-9", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(&page).unwrap(),
        "---\nfolded: \"see [[JOB-9]] and é [[JOB-9]]\"\nblock: \"first [[JOB-9]]\\nsecond\\n\"\nplain: \"one [[JOB-9]]\"\nnext: kept\n---\n# DEP-1\n"
    );
    let lint = run(dir.path(), &["lint"]);
    assert!(lint.status.success(), "{}", text(&lint.stderr));
}

fn write_topics_wiki(root: &Path, pages: &[(&str, &str)]) {
    std::fs::create_dir(root.join("topics")).unwrap();
    std::fs::write(
        root.join("wiki.toml"),
        "index = \"\"\n\n[[directories]]\npath = \"topics\"\n",
    )
    .unwrap();
    for (path, content) in pages {
        std::fs::write(root.join(path), content).unwrap();
    }
}

#[test]
fn rename_keeps_links_that_name_an_alias() {
    let dir = tempfile::tempdir().unwrap();
    write_topics_wiki(
        dir.path(),
        &[
            ("topics/Old.md", "---\naliases: [Env]\n---\n# Old\n"),
            (
                "overview.md",
                "See [[Env]], [[old#Old]] and [[Old|text]].\n",
            ),
        ],
    );

    let output = run(dir.path(), &["rename", "Old", "New", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("overview.md")).unwrap(),
        "See [[Env]], [[New#Old]] and [[New|text]].\n"
    );
}

#[test]
fn sections_rename_edits_only_fragments_of_links_to_renamed_headings() {
    let dir = tempfile::tempdir().unwrap();
    write_topics_wiki(
        dir.path(),
        &[
            ("topics/Target.md", "# Target\n\n## Setup\n"),
            ("topics/Setup Notes.md", "# Setup Notes\n"),
            (
                "overview.md",
                "See [[Target#Setup|Setup]], [[Setup Notes#Setup]], [[Missing#Setup]], [ext](https://example.com/x#setup) and [t](topics/Target.md#setup).\n",
            ),
        ],
    );

    let output = run(
        dir.path(),
        &["sections", "rename", "Setup", "Install", "--write"],
    );
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("overview.md")).unwrap(),
        "See [[Target#Install|Setup]], [[Setup Notes#Setup]], [[Missing#Setup]], [ext](https://example.com/x#setup) and [t](topics/Target.md#install).\n"
    );
}

#[test]
fn sections_rename_updates_links_from_outside_dirs_and_shifted_anchors() {
    let dir = tempfile::tempdir().unwrap();
    write_topics_wiki(
        dir.path(),
        &[
            ("topics/Target.md", "# Target\n\n## Setup\n\n## Install\n"),
            (
                "overview.md",
                "[a](topics/Target.md#setup) [b](topics/Target.md#install)\n",
            ),
        ],
    );

    let output = run(
        dir.path(),
        &[
            "sections", "rename", "Setup", "Install", "--dirs", "topics", "--write",
        ],
    );
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(
        std::fs::read_to_string(dir.path().join("topics/Target.md")).unwrap(),
        "# Target\n\n## Install\n\n## Install\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("overview.md")).unwrap(),
        "[a](topics/Target.md#install) [b](topics/Target.md#install-1)\n"
    );
}

#[test]
fn lint_labels_orphans_and_index_gaps_with_their_configured_severity() {
    let dir = tempfile::tempdir().unwrap();
    write_topics_wiki(
        dir.path(),
        &[
            ("topics/Lonely.md", "# Lonely\n"),
            ("index.md", "# Index\n"),
        ],
    );
    std::fs::write(
        dir.path().join("wiki.toml"),
        "index = \"index.md\"\n\n[checks]\norphan_pages = \"warn\"\nindex_coverage = \"warn\"\n\n[[directories]]\npath = \"topics\"\n",
    )
    .unwrap();

    let output = run(dir.path(), &["lint"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let stdout = text(&output.stdout);
    assert!(
        stdout.contains("topics/Lonely.md: warn[orphan]: has no inbound internal links"),
        "{stdout}"
    );
    assert!(
        stdout.contains("topics/Lonely.md: warn[not-in-index]: is not listed in index"),
        "{stdout}"
    );
    assert!(!stdout.contains("error["), "{stdout}");
    assert!(text(&output.stderr).contains("2 warning(s)"));
}

#[test]
fn lint_reports_bare_mentions_at_their_configured_severity() {
    let dir = tempfile::tempdir().unwrap();
    write_topics_wiki(
        dir.path(),
        &[
            ("topics/Target.md", "# Target\n"),
            ("topics/Lonely.md", "# Lonely\n\nSee [[Target]].\n"),
            ("notes.md", "# Notes\n\nLonely pages exist.\n"),
        ],
    );

    let output = run(dir.path(), &["lint"]);
    let stdout = text(&output.stdout);
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        [
            "notes.md:3:1: warn[bare-mention]: \"Lonely\" should link to Lonely",
            "topics/Lonely.md: error[orphan]: has no inbound internal links",
        ],
        "findings are sorted by path, whatever check reported them"
    );
    assert_eq!(output.status.code(), Some(2));

    std::fs::write(
        dir.path().join("wiki.toml"),
        "index = \"\"\n\n[checks]\norphan_pages = \"off\"\nbare_mentions = \"error\"\n\n[[directories]]\npath = \"topics\"\n",
    )
    .unwrap();
    let output = run(dir.path(), &["lint"]);
    assert_eq!(output.status.code(), Some(2), "{}", text(&output.stdout));
    assert!(
        text(&output.stdout).contains("notes.md:3:1: error[bare-mention]"),
        "{}",
        text(&output.stdout)
    );
}

#[test]
fn links_queries_exit_2_on_any_finding_whatever_its_severity() {
    let dir = tempfile::tempdir().unwrap();
    write_topics_wiki(dir.path(), &[("topics/Lonely.md", "# Lonely\n")]);
    std::fs::write(
        dir.path().join("wiki.toml"),
        "index = \"\"\n\n[checks]\norphan_pages = \"off\"\n\n[[directories]]\npath = \"topics\"\n",
    )
    .unwrap();

    let output = run(dir.path(), &["links", "orphans"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        text(&output.stdout),
        "topics/Lonely.md: error[orphan]: has no inbound internal links\n"
    );

    let clean = run(dir.path(), &["links", "check"]);
    assert!(clean.status.success(), "{}", text(&clean.stdout));
    assert_eq!(text(&clean.stdout), "");
}

#[test]
fn links_fix_write_prints_one_updated_line_per_changed_file() {
    let dir = tempfile::tempdir().unwrap();
    write_topics_wiki(
        dir.path(),
        &[
            ("topics/Target.md", "# Target\n"),
            ("a.md", "Target here.\n"),
            ("b.md", "No mention.\n"),
        ],
    );

    let output = run(dir.path(), &["links", "fix", "--write"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout), "updated a.md\n");
}

#[test]
fn page_arguments_accept_a_path_to_a_page() {
    let dir = tempfile::tempdir().unwrap();
    write_topics_wiki(
        dir.path(),
        &[
            ("topics/DEP-1.md", "# DEP-1\n"),
            ("overview.md", "See [[DEP-1]].\n"),
        ],
    );
    std::fs::create_dir(dir.path().join("topics/archive")).unwrap();

    let refs = run(dir.path(), &["refs", "to", "topics/DEP-1.md"]);
    assert!(refs.status.success(), "{}", text(&refs.stderr));
    assert_eq!(text(&refs.stdout), "overview.md -> topics/DEP-1.md\n");

    let moved = run(
        dir.path(),
        &["move", "topics/DEP-1.md", "topics/archive", "--write"],
    );
    assert!(moved.status.success(), "{}", text(&moved.stderr));
    assert_eq!(
        text(&moved.stdout),
        "moved topics/DEP-1.md -> topics/archive/DEP-1.md\n"
    );
    assert!(dir.path().join("topics/archive/DEP-1.md").is_file());
}

#[test]
fn page_argument_errors_repeat_the_input_and_say_what_is_expected() {
    let dir = tempfile::tempdir().unwrap();
    write_topics_wiki(
        dir.path(),
        &[("topics/DEP-1.md", "# DEP-1\n"), ("loose.md", "# Loose\n")],
    );
    std::fs::write(
        dir.path().join("wiki.toml"),
        "index = \"\"\nverbatim = [\"raw/\"]\n\n[[directories]]\npath = \"topics\"\n",
    )
    .unwrap();
    std::fs::create_dir(dir.path().join("raw")).unwrap();
    std::fs::write(dir.path().join("raw/DEP-2.md"), "# DEP-2\n").unwrap();

    let cases: [(&[&str], &str); 6] = [
        (
            &["move", "DEP-9", "topics"],
            "error: no page named 'DEP-9': expected a page name or alias, or a path to a page\n",
        ),
        (
            &["rename", "topics/DEP-9.md", "DEP-10"],
            "error: 'topics/DEP-9.md' is not a page: no such file\n",
        ),
        (
            &["move", "loose.md", "topics"],
            "error: 'loose.md' is not a page: it is outside the configured wiki directories\n",
        ),
        (
            &["move", "raw/DEP-2.md", "topics"],
            "error: 'raw/DEP-2.md' is not a page: it is verbatim or ignored\n",
        ),
        (
            &["refs", "to", "../outside.md"],
            "error: '../outside.md' is not a page: it is outside the wiki root\n",
        ),
        (
            &["refs", "from", "Unknown Page"],
            "error: no page named 'Unknown Page': expected a page name or alias, or a path to a page\n",
        ),
    ];
    for (args, expected) in cases {
        let output = run(dir.path(), args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert_eq!(text(&output.stderr), expected, "{args:?}");
    }
}

#[test]
fn links_fix_joins_a_mention_split_by_a_line_break_in_either_style() {
    for (style, expected) in [
        (
            "obsidian",
            "> We train in a [[named-environment|named environment]] here.\n",
        ),
        (
            "markdown",
            "> We train in a [named environment](concepts/named-environment.md) here.\n",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        write_alias_fixture(
            dir.path(),
            &format!(
                "index = \"\"\n\n[linking]\nlink_style = \"{style}\"\n\n[[directories]]\npath = \"concepts\"\n"
            ),
            "named environment",
        );
        std::fs::write(
            dir.path().join("overview.md"),
            "> We train in a named\n> environment here.\n",
        )
        .unwrap();

        let check = run(dir.path(), &["links", "check"]);
        assert_eq!(
            text(&check.stdout),
            "overview.md:1:17: error[bare-mention]: \"named environment\" should link to named-environment\n",
            "{style}"
        );

        let fix = run(dir.path(), &["links", "fix", "--write"]);
        assert!(fix.status.success(), "{}", text(&fix.stderr));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("overview.md")).unwrap(),
            expected,
            "{style}"
        );
    }
}

#[test]
fn page_arguments_try_names_first_as_an_alias_may_contain_a_slash() {
    let dir = tempfile::tempdir().unwrap();
    write_topics_wiki(
        dir.path(),
        &[
            (
                "topics/Transport.md",
                "---\naliases: [\"TCP/IP\"]\n---\n# Transport\n",
            ),
            ("overview.md", "See [[TCP/IP]].\n"),
        ],
    );

    let refs = run(dir.path(), &["refs", "to", "TCP/IP"]);
    assert!(refs.status.success(), "{}", text(&refs.stderr));
    assert_eq!(text(&refs.stdout), "overview.md -> TCP/IP\n");
}

#[test]
fn findings_quoting_multiline_source_print_on_one_line() {
    let dir = tempfile::tempdir().unwrap();
    write_topics_wiki(
        dir.path(),
        &[("topics/A.md", "# A\n\nSee [some\ntext](missing.md) here.\n")],
    );

    let output = run(dir.path(), &["links", "broken"]);
    assert_eq!(output.status.code(), Some(2));
    let stdout = text(&output.stdout);
    assert_eq!(stdout.lines().count(), 2, "{stdout}");
    assert!(
        stdout.starts_with("topics/A.md:3:5: error[broken-link]: [some text](missing.md)\n  -> "),
        "{stdout}"
    );
}
