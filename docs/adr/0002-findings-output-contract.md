# Findings output contract

Every command that reports findings (`lint`, `links check`, `links broken`, `links orphans`) prints each one to stdout as `path[:line:col]: severity[tag]: message`, with an optional `  -> detail` line, and prints summaries to stderr. Exit code 2 means findings; 1 means the tool failed. Hooks and editors parse this output, so it must stay stable and must not let a crash look like a finding or the reverse. A finding is always one line: line breaks in a message, which can quote source, print as spaces. `col` is a 1-based byte column, as it was before this contract.

`lint` applies `[checks]` and rule severities and exits 2 only on error-severity findings. A `links` query is an explicit question: it ignores severities, labels every finding `error`, and exits 2 on any finding.

## Considered Options

- Findings on stderr, as `lint` printed them before: rejected because findings are the command's output and hooks read stdout.
- Exit 1 for findings, as `links broken` did before: rejected because 1 is also the runtime-error code.
