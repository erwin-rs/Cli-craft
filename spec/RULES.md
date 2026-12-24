# Rules

Behavior the app must keep, learned from corrections. Add one with `rust-anything rules --add`.

- Zero unsafe Rust anywhere in src/ and zero unwrap()/expect()/panic! on runtime error paths.
- stdout must contain only valid structured contract output in JSON/NDJSON/TOON mode; all logs and RFC 9457 error envelopes go strictly to stderr.
- Never block on stdin or launch an interactive REPL by default; bare invocation prints concise help and exits 0.
- Global flags (--json, --format, --fields, --limit, --cursor, --max-bytes, --full, --dry-run, --no-input, -q, -v) must work both before and after subcommands.
- Never write dotfiles directly into $HOME; store all config/state/cache strictly under XDG Base Directory v0.8 paths.
- Never emit ANSI escapes when !isatty(stdout), NO_COLOR is set, or TERM=dumb, and never send outbound telemetry.
- Always redact credentials to [REDACTED] in all outputs and errors. Generated clients compare whole words of a field name and only hide text, so pagination tokens, record keys and counters stay intact.
- Never fall back silently to mock/stub behavior; missing backends or failed checks must exit non-zero truthfully.
- All file writes must be crash-safe atomic (temp file + sync_all + flock + rename).
