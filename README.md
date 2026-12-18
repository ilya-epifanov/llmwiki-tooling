# `llmwiki-tool` - CLI for managing LLM-wikis

A Rust CLI for managing [LLM-wikis](https://github.com/karpathy/LLM-wiki) — Markdown knowledge bases with Obsidian and regular Markdown links.

Designed to simplify an LLM agent's job of keeping the wiki clean: fix broken links, rename pages with full reference updates, detect orphans, and lint against configurable rules — all through commands that produce structured output and save tokens.

The tool is **not opinionated**. It adapts to your wiki's structure via `wiki.toml` configuration rather than imposing conventions.

See also: [wikidesk](https://github.com/ilya-epifanov/wikidesk) — a companion server that lets multiple AI agents share a wiki and dispatch research requests.

## Installation

> Install inside your LLM-wiki environment.

<details>
<summary>macOS / Linux (pre-built binary)</summary>

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/ilya-epifanov/llmwiki-tooling/releases/latest/download/llmwiki-tooling-installer.sh | sh
```

</details>

<details>
<summary>Windows (pre-built binary)</summary>

```powershell
powershell -ExecutionPolicy ByPass -c "irm https://github.com/ilya-epifanov/llmwiki-tooling/releases/latest/download/llmwiki-tooling-installer.ps1 | iex"
```

</details>

<details>
<summary>From source (any platform with Rust 1.85+)</summary>

```sh
cargo install llmwiki-tooling
```

</details>

## Setup

Once installed, tell your wiki-maintaining agent:

> Run `llmwiki-tool setup prompt` and follow the instructions to configure the tool for this wiki.

The setup prompt walks the agent through scanning your wiki structure and generating a `wiki.toml` config file.

## Configuration

The tool reads `wiki.toml` from the wiki root. The agent can generate this automatically via the setup prompt, or you can create one manually:

```bash
llmwiki-tool setup init              # Generate wiki.toml from detected structure
llmwiki-tool setup example-config    # Output annotated wiki.toml with all options
```

Internal links are scanned repo-wide across non-verbatim Markdown, including links inside frontmatter string values such as `refines: "[[JOB-2]]"` (quote them: unquoted `[[...]]` is a YAML list). Every YAML scalar style is supported, including values folded over several lines. A value whose links change is written back whole: single-quoted values stay single-quoted when they fit on one line, others become double-quoted. Reference-style links are never generated inside frontmatter. Obsidian links resolve configured pages by filename stem or `aliases:` frontmatter; regular Markdown links resolve any scanned file by its relative `.md` path. Configured page names and aliases remain repository-wide and case-insensitively unique. Unmanaged files may share those stems because they are path-addressed only.

Both styles are always accepted, including mixed documents. `[linking].link_style` controls newly generated links and the explicit `links format` command; unrelated commands preserve existing syntax. Markdown repositories may set `reference_style_threshold` to use Reference-style links when one document links to the same target page repeatedly. With `reference_style = "shortcut"` (and a threshold of 1 for every link), a link whose text is the target's page name or an alias is written as `[compute job]`, with one definition per label at the end of the file, so the source reads like the rendered text.

Page categories:

- **Managed pages** are `.md` files under declared `[[directories]]`. They are governed wiki entries: rules, orphans, index coverage, and auto-link candidate generation apply.
- **Unmanaged pages** are non-verbatim `.md` files outside declared `[[directories]]`. They are path-addressable with Markdown links and can link to managed pages, but they are not Obsidian name/alias targets and do not have required orphan/index/rule coverage.
- **Verbatim pages** match `verbatim = ["drafts/", "exports/"]` or ignore patterns. They are skipped entirely by link scans, rewrites, and lint checks.

Broken-link lint uses `[checks].broken_links` for managed pages (default: `error`, reported as `broken-link`) and `[checks].unmanaged_broken_links` for unmanaged pages (default: `warn`, reported as `unmanaged-broken-link`). Verbatim pages emit no link warnings or errors.

Reference definitions are checked in every non-verbatim file. `[checks].conflicting_definitions` (default: `error`) reports a definition whose label is one page's name or alias but whose destination is a different page. `[checks].unused_definitions` (default: `warn`) reports a definition that no reference link or image uses.

<details>
<summary>Command reference</summary>

### Links

```bash
llmwiki-tool links check       # Find bare mentions that should be internal links
llmwiki-tool links fix         # Auto-link bare mentions (dry-run by default, --write to apply)
llmwiki-tool links format      # Convert resolvable links to the configured style
llmwiki-tool links broken      # Find internal links pointing to missing pages/fragments
llmwiki-tool links orphans     # Find pages with no inbound internal links
```

Bare mentions match a page's filename stem or any of its `aliases:` frontmatter entries, ignoring ASCII case. A page named `named-environment.md` with `aliases: [named environment]` matches the prose "Named environment". `links fix` keeps the matched text as the link text, for example `[Named environment](concepts/named-environment.md)` or `[[named-environment|Named environment]]`.

A name split by a soft line break, as in `named\nenvironment`, still matches, also inside lists and blockquotes. `links fix` joins the two lines into one, since an Obsidian link cannot span lines; the line may then need rewrapping. A hard line break, emphasis or a link boundary inside the name stops the match.

### Rename

```bash
llmwiki-tool rename "Old Page" "New Page"         # Rename page with full reference update (dry-run)
llmwiki-tool rename "Old Page" "New Page" --write # Apply changes
```

Updates Obsidian links and relative inline or Reference-style Markdown destinations across non-verbatim Markdown.

### Move

```bash
llmwiki-tool move "Page Name" archive/topics         # Dry-run
llmwiki-tool move "Page Name" archive/topics --write # Move and rebase relative markdown links
```

Moves a page file and updates relative inline and Reference-style Markdown destinations that would otherwise point at the old location. Obsidian links usually do not need updates because resolution is name-based.

`move`, `rename` and `refs to|from` take a page name, an alias, or a path to the page relative to the wiki root (anything containing `/` or ending in `.md`), such as `topics/DEP-1.md`. They fail when the argument names no page, and say why.

### Sections

```bash
llmwiki-tool sections rename "Key results" "Key findings"                  # Dry-run
llmwiki-tool sections rename "Key results" "Key findings" --write          # Apply
llmwiki-tool sections rename "Old heading" "New heading" --dirs papers/    # Limit scope
```

Renames headings and updates Obsidian heading fragments plus GitHub-compatible Markdown heading fragments.

### References

```bash
llmwiki-tool refs to "Page Name"    # Pages that link to the given page
llmwiki-tool refs from "Page Name"  # Pages the given page links to
llmwiki-tool refs graph             # Full link graph
```

### Frontmatter

```bash
llmwiki-tool frontmatter get path/to/file.md           # Extract frontmatter as JSON
llmwiki-tool frontmatter get path/to/file.md tags      # Extract specific field
llmwiki-tool frontmatter set path/to/file.md tags "a,b,c"
```

### Lint

```bash
llmwiki-tool lint                   # Run all checks (structural + configured rules)
llmwiki-tool lint --severity error  # Only errors
llmwiki-tool lint --severity warn   # Only warnings
```

Every finding is one stdout line, `path[:line:col]: severity[tag]: message`, sometimes followed by an indented `-> detail` line; the summary goes to stderr. `lint` exits 2 when it reports an error-severity finding. The `links check`, `links broken` and `links orphans` queries ignore configured severities, label every finding `error`, and exit 2 on any finding. Exit code 1 means the tool itself failed. `links fix --write` and `move --write` print one `updated <path>` or `moved <old> -> <new>` line per change, so a hook can pass changed files to a formatter:

```bash
llmwiki-tool links fix --write | sed -n 's/^updated //p' | xargs -r prettier --prose-wrap always --write
```

`[checks].bare_mentions` (default: `warn`) makes `lint` report bare mentions too.

A `forbidden-pattern` rule reports text that matches a regex in the Markdown regions it names, such as `in = ["prose", "inline-code"]`; code blocks of every fence style are matched only when `code-block` is named. `citation-pattern` takes the same `in` field and matches the whole file when it is omitted. See `llmwiki-tool setup example-config` for the region names.

Rules can be scoped by directory (`dirs = ["topics"]`), frontmatter predicate (`when = "type == concept"`), or both. `[checks].empty_rule_scope` (default: `error`) reports a scope that selects no managed page and each `dirs` entry that matches none, so a typo or an empty directory cannot turn a rule into a silent no-op. Set `allow_empty_scope = true` on a rule, or on one side of a `reciprocal-link` rule, when an empty scope is expected.

### Scan

```bash
llmwiki-tool scan    # Output per-directory statistics (file counts, frontmatter fields, headings)
```

</details>

## Building from source

```bash
cargo build --release
cargo test
cargo clippy -- -D warnings
```

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this project by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
