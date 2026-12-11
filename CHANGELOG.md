# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.1](https://github.com/ilya-epifanov/llmwiki-tooling/compare/v0.3.0...v0.3.1) - 2026-12-11

### Added

- lint conflicting and unused reference definitions
- shortcut reference links
- format links by repository style
- treat Markdown links as wiki edges

### Fixed

- link hand-typed bracketed mentions without nesting
- auto-link aliases and keep mention text
- scope page names to configured pages
- handle CommonMark destination edge cases
- preserve internal link semantics

### Other

- explain repository link styles
- cargo update

### Added

- first-class Obsidian and Markdown internal-link parsing
- explicit repository-configured link formatting with optional Reference-style links
- bare-mention auto-linking also matches frontmatter `aliases:`, so page files can use names like `named-environment.md`
- `reference_style = "shortcut"` writes Reference-style links as `[text]` when the text is the target's page name or an alias
- `conflicting_definitions` lint check (error by default): a reference definition whose label is one page's name or alias but points at another page
- `unused_definitions` lint check (warning by default): a reference definition no link or image uses

### Changed

- `linking.exclude` filters individual page names and aliases; an excluded name no longer stops a page's aliases from auto-linking
- `links check` reports the matched text and its target page

### Fixed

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
