# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.4.0](https://github.com/ilya-epifanov/llmwiki-tooling/compare/v0.3.0...v0.4.0) - 2026-12-18

### Added

- forbidden-pattern rule and regions for citation-pattern
- match page names across soft line breaks
- resolve page arguments in one place
- [**breaking**] report rule scopes that select no page
- [**breaking**] report every finding in one located format
- rewrite frontmatter links in any YAML scalar style
- reciprocal-link rule over frontmatter fields
- treat frontmatter links as internal links
- lint conflicting and unused reference definitions
- shortcut reference links
- format links by repository style
- treat Markdown links as wiki edges

### Fixed

- address review findings on findings output and regions
- label lint findings with their check's severity
- select links to rewrite by resolving them
- link hand-typed bracketed mentions without nesting
- auto-link aliases and keep mention text
- scope page names to configured pages
- handle CommonMark destination edge cases
- preserve internal link semantics

### Other

- simplify text runs, link destinations and scope checks
- explain repository link styles
- cargo update

### Added

- first-class Obsidian and Markdown internal-link parsing
- explicit repository-configured link formatting with optional Reference-style links
- bare-mention auto-linking also matches frontmatter `aliases:`, so page files can use names like `named-environment.md`
- `reference_style = "shortcut"` writes Reference-style links as `[text]` when the text is the target's page name or an alias
- `conflicting_definitions` lint check (error by default): a reference definition whose label is one page's name or alias but points at another page
- `unused_definitions` lint check (warning by default): a reference definition no link or image uses

- links in frontmatter string values are first-class: lint checks them, they count as inbound links, and `rename`, `move`, `sections rename` and `links format` rewrite them in any YAML scalar style (`links format` keeps them inline)

- `reciprocal-link` rule: pages on two sides must link each other through frontmatter fields, optionally with an exact link count
- `bare_mentions` lint check (warning by default): plain text naming a page or alias that is not an internal link
- lint findings show the line and column where the check can locate them
- `links check`, `links fix` and the `bare_mentions` check match a name split by a soft line break; `links fix` joins it onto one line
- `forbidden-pattern` rule: report text matching a regex in named Markdown regions (`prose`, `heading`, `inline-code`, `code-block`, `html`, `link-text`, `link-destination`, `frontmatter`), with a configured message; a pattern that matches empty text is rejected at config load
- `citation-pattern` takes an optional `in` list of regions; without it, it matches the whole file as before
- `move`, `rename` and `refs` accept a path to a page relative to the wiki root, such as `docs/deployment/DEP-1.md`, as well as a page name or alias
- `empty_rule_scope` lint check (error by default): a rule scope that selects no managed page, or a `dirs` entry that matches none; rules opt out with `allow_empty_scope = true`
- Markdown image links to wiki pages (`![](Page.md)`) are internal links: lint checks them, and `rename` and `move` update them

### Changed

- `linking.exclude` filters individual page names and aliases; an excluded name no longer stops a page's aliases from auto-linking
- `links check` reports the matched text and its target page
- **breaking:** every finding prints to stdout as `path[:line:col]: severity[tag]: message`, sorted by path; `lint` used to print `severity[tag]: message` to stderr
- **breaking:** `links check`, `links broken` and `links orphans` exit 2 on any finding; `links check` and `links orphans` used to exit 0, and `links broken` exited 1, the code for a tool failure
- **breaking:** `empty_rule_scope` defaults to `error`, so `lint` exits 2 for a wiki whose rule has a `dirs` entry or a `when` predicate that matches no page; set `allow_empty_scope = true` on rules where that is expected
- lint reports broken links in unmanaged files as `unmanaged-broken-link`, matching the `unmanaged_broken_links` setting

### Fixed

- page-not-found errors repeat the argument as typed instead of lowercased, and say that a page name, alias or path is expected; a path that is not a page says whether it is outside the wiki root, missing, verbatim or ignored, or outside the wiki directories
- `refs to` and `refs from` fail on an unknown page instead of reporting no links
- lint labels orphan and index-coverage findings with their configured severity; they were always labelled `error`
- `rename` keeps links that name the page by an alias, which still resolve after the rename
- `rename` updates every mirror path reference in a file, not only the first
- `sections rename` changes only the heading part of links that point at a renamed heading; it no longer edits external URLs, broken links or page names that contain the heading text
- `sections rename --dirs` also updates links from files outside the given directories, and Markdown anchors of later duplicate headings that shift
- allow unmanaged path-addressed Markdown to share filename stems with managed pages
- `links fix` keeps the mention's original text, including capitalization, as the link text
- Reference-style links reuse an existing definition for the same page instead of adding a numbered duplicate
- `links format` no longer leaves a stray `[]` when it rewrites a collapsed reference link `[text][]`
- generated `[text]` links that would parse as something else, such as before `(`, are written as `[text][]`
- `links fix` replaces a hand-typed `[mention]` or `[mention][]` that has no definition, instead of nesting a new link inside its brackets

## [0.3.0](https://github.com/ilya-epifanov/llmwiki-tooling/compare/v0.2.0...v0.3.0) - 2026-07-05

### Added

- support repo-wide wiki scans

### Other

- describe wiki configuration model

## [0.2.0](https://github.com/ilya-epifanov/llmwiki-tooling/compare/v0.1.1...v0.2.0) - 2026-07-02

### Other

- Make wiki scan ignores configurable
- update ignore lockfile
- Fix relative root path handling
- Fix serde_yml API drift

## [0.1.1](https://github.com/ilya-epifanov/llmwiki-tooling/compare/v0.1.0...v0.1.1) - 2026-04-13

### Other

- update dependencies and bump rust-version to 1.87
- move cargo-dist config from dist.toml to Cargo.toml
