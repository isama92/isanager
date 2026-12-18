# Decisions

Where the Rust isanager deliberately behaves differently from the original Python version (archived at https://github.com/isama92/isanager-python), and why. Each entry answers an item from the "Decisions to record" checklist of the migration inventory (D1 to D12) or a gap found while reading the code (D13 and later). The inventory, `RUST_MIGRATION.md`, was deleted after the migration. "Part N" and "Parts" below refer to its parts: read it with `git show f580aee:RUST_MIGRATION.md`. All entries were confirmed by the project owner on 2026-11-28, except where an entry gives a later date. Choices are "keep" (Python parity), "fix" or "defer" (known limitation, handled later).

Exit codes used below are defined in D11.

## D1. Config and `.env` location

- **Python:** reads `.env` and `config.yaml` from the current working directory. The README shell function `pushd`es into the repo for this reason.
- **Choice:** fix.
- **Rust:** `config.yaml` and `isanager.ini` (D20) are read from one config directory: `$ISANAGER_CONFIG_DIR` if set and non empty, otherwise `$XDG_CONFIG_HOME/isanager` if it is non empty and absolute (as the XDG spec requires), otherwise `$HOME/.config/isanager`. There is no CWD fallback. If none of the three applies, isanager prints `cannot find the config directory: set ISANAGER_CONFIG_DIR, XDG_CONFIG_HOME or HOME` to stderr and exits 2 (added in Part 2).
- **Why:** the binary can run from any directory without a wrapper, and a stray `config.yaml` in the current directory is never picked up by accident. Tests point `ISANAGER_CONFIG_DIR` at a temporary directory.
- **Later:** the service list can live elsewhere through `[services] config_file` in `isanager.ini` (D29). `isanager.ini` itself always stays in the config dir.
- **Parts:** 0, 2, 3, 12.

## D2. `-h` behaviour

- **Python:** argparse prints help, `SystemExit` is swallowed, then `Command is required` is logged. Parse errors also end in `Command is required`.
- **Choice:** fix.
- **Rust:** `-h`/`--help` prints help and exits 0. `-V`/`--version` prints the version and exits 0. Parse errors (unknown command, unknown flag, no arguments) print the CLI library's message and exit 2.
- **Why:** standard CLI behaviour, and a parse error is reported precisely instead of as a missing command.
- **Parts:** 1, 4, 11.

## D3. Invalid `LOG_LEVEL`

- **Python:** raises `ValueError` and crashes with a traceback.
- **Choice:** fix.
- **Rust:** the level now comes from `isanager.ini` (D20). An invalid value prints `invalid log level '<value>' in <path to isanager.ini>, expected one of error, warning, info, debug` to stderr and exits 2. Matching stays exact and lowercase (`DEBUG`, `warn` and an empty value are invalid), and a missing file or key still means `error`. The CLI is parsed before the file is read, so `--help`, `--version` and parse errors work even with an invalid level (Python crashed on `LOG_LEVEL=bad isanager --help`).
- **Parts:** 2.

## D4. Missing or malformed `config.yaml`

- **Python:** logs `config.yaml not found` or `config.yaml is empty or malformed` (top level not a mapping), then crashes with `AttributeError`. A YAML syntax error crashes even earlier with a `yaml.YAMLError` traceback, because parsing is not wrapped in a `try`.
- **Choice:** fix.
- **Rust:** logs the same messages including the resolved path and exits 2. A YAML syntax error logs `config.yaml is empty or malformed` with the parser's message and location, and also exits 2.
  - Messages: `<path> not found`, `<path> is empty or malformed` and `<path> is empty or malformed: <parser message>`, where `<path>` is the full path of the service list: `config.yaml` in the config dir, or `[services] config_file` (D29).
  - A file with several YAML documents (`---`) is malformed (PyYAML's `safe_load` also rejects it, with a traceback).
  - A file that exists but cannot be read (a directory, no permission, not UTF-8) logs `cannot read <path>: <reason>` and exits 2, like `isanager.ini` (D20).
  - Added while implementing Part 3.
- **Parts:** 3, 11.

## D5. String normalisation and case sensitivity

- **Python:** YAML scalars keep their type, so `code: 2024` can never match a CLI target. Targets are lowercased but config values are not, so a `code` with uppercase letters can never match. A service that is not a mapping crashes later.
- **Choice:** fix.
- **Rust:**
  - `code`, `path`, `name` and `group` that are integers, floats or booleans are converted to strings at load time.
  - `code` and `group` are compared with targets case insensitively: both sides are lowercased (Rust `to_lowercase`, like Python's `lower`), not fully case folded, so `straße` does not match `STRASSE`. The original text is kept for display.
  - A service that is not a mapping, or a `code`, `path`, `name` or `group` that is a list or mapping, is a load error naming the service position. Exit 2.
  - YAML `null` counts as missing, so validation rules 8 and 9 still apply as in Python. `services` missing or `null` is an empty list, as in Python.
  - Error messages (added in Part 3): ``<path>: `services` must be a list``, `<path>: service <n> is not a mapping` and ``<path>: service <n> `<field>` must be a string, number or boolean``, with `<n>` counted from 1.
- **Parts:** 3, 4, 5.

## D6. Pure validation

- **Python:** `verify()` fills `name = code` while validating.
- **Choice:** fix.
- **Rust:** `name` defaults to `code` when the config is loaded. Validation only reads the config and returns the first failing rule.
- **Parts:** 3, 4.

## D7. Per service error handling

- **Python:** a missing env var in a path, a missing directory or `docker` missing from `PATH` raises an exception that aborts the whole run.
- **Choice:** fix.
- **Rust:** these errors fail only that service. The error is logged and the loop continues with the next service. The run exits 1.
- **Parts:** 7, 8, 9.

## D8. `update` short circuit

- **Python:** runs `pull`, `up -d --force-recreate` and `image prune -f` even if `pull` fails, recreating with the stale image.
- **Choice:** fix.
- **Rust:** per service, `docker compose up -d --force-recreate` runs only when `docker compose pull` succeeded.
- **Parts:** 8.

## D9. `docker image prune` once per run

- **Python:** `docker image prune -f` is global but runs once per service.
- **Choice:** fix.
- **Rust:** `docker image prune -f` runs once after all services, and only if at least one service was recreated successfully. A failing prune is logged and the run exits 1.
  - It runs in the path of the last service that was recreated (prune is global, so the folder does not matter, and that one is known to exist).
  - A failing prune logs `docker image prune -f failed` at error, even when docker printed nothing (added in Part 8).
- **Parts:** 8.

## D10. End of run summary

- **Python:** no summary.
- **Choice:** fix.
- **Rust:** after `up`, `down`, `update` and `recreate`, a summary line is always printed to stdout, for example `3 ok, 2 failed: foo, bar` or `1 ok`. Services are listed by display name.
  - When every service failed it reads `0 ok, 2 failed: foo, bar`. Failed services are listed in run order.
  - A failed prune (D9) is not part of the summary. Its own error line reports it.
  - In `update`, a service counts as ok only when both `pull` and `up -d --force-recreate` succeeded (D8). As in Python for every command, no extra line says which step failed: the failing step's output is dumped at error if it printed any (Part 7a), `[<name>] command failed` is logged at debug, and the summary names the service (added in Part 8).
- **Parts:** 8.

## D11. Exit codes

- **Python:** always 0.
- **Choice:** fix.
- **Rust:**

  | Code | Meaning |
  |---|---|
  | 0 | Everything succeeded. `logs` interrupted with Ctrl+C is a success. |
  | 1 | At least one service failed, `status` produced an error row or could not write its table (D27), the final prune failed, `self-update` failed (D31), `check-disabled` found a running or unreadable disabled service (D33), or `suspend`/`resume` could not read a state, save or update the list, or start or stop a service (D34). |
  | 2 | Usage or configuration error: CLI parse error, validation failure, missing or malformed `config.yaml`, invalid `LOG_LEVEL`. |

- **Parts:** 1 to 4, 8 to 11.

## D12. Column width

- **Python:** widths counted in code points (`len`).
- **Choice:** fix.
- **Rust:** widths use terminal display width (`unicode-width`, without its CJK ambiguous width tables), so names with wide characters stay aligned. Identical to Python for printable ASCII. Control characters can differ: `\r\n` counts as one column where Python counts two.
- **Parts:** 10d.

## D13. Malformed `.env` lines

- **Python:** python-dotenv skips lines it cannot parse.
- **Choice:** keep the lenient behaviour.
- **Rust:** superseded by D20 (there is no `.env` any more). The lenient behaviour carries over to `isanager.ini`: a line it cannot parse is skipped with a warning.
- **Parts:** 2.

## D14. Deduplication of targets

- **Python:** deduplicates resolved services by dict equality, so two identical service entries collapse into one.
- **Choice:** fix.
- **Rust:** deduplicates by position in `config.yaml`. Each config entry is its own service.
- **Parts:** 5.

## D15. Relative service paths

- **Python:** `path` is used as the `cwd` of the docker child as is. Because Python reads `config.yaml` from the current directory and the README wrapper `pushd`es into the repo, a relative `path` resolves against the directory holding the config.
- **Choice:** fix (first deferred, fixed on 2026-11-29 after the migration, confirmed by the owner).
- **Rust:** with D1 the config lives in the config dir, so there is no folder a relative path naturally belongs to. A new optional setting gives it one:
  - `isanager.ini`, section `[services]`, key `base_dir`. Its value is expanded like a service path (`${VAR}` and `$VAR`, D28) and must then be absolute. An empty value means not set. A relative value prints `invalid base_dir '<value>' in <path to isanager.ini>: must be an absolute path` and a variable that is not set prints `<the D22 missing variable text> in <path to isanager.ini>`. Both exit 2. The folder itself is not checked at startup: a missing one shows as `path not found` per service.
  - A service `path` is expanded first (`${VAR}`, `$VAR`). An absolute result is used as it is. A relative result is joined to `base_dir` when it is set, and otherwise starts from the directory isanager is run from, as before. (Since D29, a `config_file` set in `isanager.ini` provides `base_dir` when it is not set: its folder.)
  - A path that is empty, as written or after expansion (`path: ''`, or `$VAR` set to an empty value), is always `path not found`, never `base_dir` itself.
  - The same rules apply to `up`, `down`, `update`, `recreate`, `logs` and `status`.
- **Why:** the owner keeps every service in one folder. `base_dir` lets `config.yaml` use short relative paths that mean the same thing wherever isanager is run, while absolute paths and the previous behaviour keep working.
- **Parts:** 3, 6, 7, 10a, 12.

## D16. Abbreviated long options

- **Python:** argparse accepts any unambiguous prefix of a long option (`allow_abbrev` is on by default), so `--gr` means `--group`, `--a` means `--all` and `--no-f` means `--no-follow`. `RUST_MIGRATION.md` does not mention this.
- **Choice:** fix.
- **Rust:** only the full option names are accepted. A prefix such as `--gr` is a parse error (exit 2, D2).
- **Why:** abbreviations are undocumented, and a prefix that works today can become ambiguous or change meaning when an option is added later.
- **Parts:** 1.

## D17. Targets after a flag

- **Python:** `targets` (`nargs="*"`) only takes the first run of positionals, so `isanager up a -g b` fails with `unrecognized arguments: b`. `up -g a b` and `up a b -g` work. Part 1 said flags may appear between positionals, which the code contradicts.
- **Choice:** fix.
- **Rust:** flags may appear anywhere, so `up a -g b` targets `a` and `b` with `-g`.
- **Why:** where a flag sits does not change its meaning, and rejecting it would need custom parsing on top of clap.
- **Parts:** 1.

## D18. Help output

- **Python:** argparse's help, listing each flag with its negation (`-g, --group, --no-group`).
- **Choice:** fix.
- **Rust:** clap's help format, with the description and argument help texts copied from Python. `--no-group`, `--no-all` and `--no-follow` still work (last one wins) but are hidden from `--help`, and `-V`/`--version` is added (D2).
- **Why:** shorter help. The negations are kept for scripts that use them.
- **Parts:** 1.

## D19. Targets that are not valid UTF-8

- **Python:** accepts them through surrogateescape, then validation fails with `Service code '...' does not exist`.
- **Choice:** fix.
- **Rust:** a target that is not valid UTF-8 is a parse error with clap's message, exit 2 (D2).
- **Why:** codes and groups in `config.yaml` are UTF-8, so such a target can never match. Both versions fail, and Rust fails earlier.
- **Parts:** 1.

## D20. `isanager.ini` replaces `.env` and `LOG_LEVEL`

- **Python:** loads `.env` into the process environment without overriding existing variables. Its values reach `${VAR}` expansion in service paths and every `docker` child. `LOG_LEVEL` (from the real environment or `.env`) sets the log level.
- **Choice:** fix (confirmed by the owner on 2026-11-28 while planning Part 2).
- **Rust:**
  - `.env` is not read. The `LOG_LEVEL` environment variable is ignored.
  - The log level is read from `isanager.ini` in the config dir (D1): section `[logging]`, key `level`. A missing file or key means `error`. An invalid value exits 2 (D3).
  - Format: `[section]` headers and `key = value` lines, split on the first `=`, both sides trimmed. Blank lines and lines starting with `;` or `#` are skipped. Section and key names are case insensitive, unknown ones are ignored, and the last value wins. No inline comments, and a leading UTF-8 byte order mark is skipped.
  - Any other line, or a key before the first section, logs the warning `isanager.ini line <n> ignored` and the run continues. These warnings are shown whatever the level, because a broken `level` line is exactly what would hide them (python-dotenv's warnings also showed at the default level).
  - If the file cannot be read for any reason other than not existing (it is a directory, no permission, not UTF-8, or the config dir itself is not a directory), isanager prints `cannot read <path>: <reason>` to stderr and exits 2.
  - At debug level `<path to isanager.ini> loaded` is logged. Python's `.env not found` has no equivalent, because debug can only be switched on by a file that exists.
  - `${VAR}` expansion (Part 6) and the `docker` child environment (Part 7) only see the real process environment.
- **Why:** in practice `.env` only held `LOG_LEVEL`. A settings file in the config dir is explicit, and it avoids building an environment overlay to make up for `std::env::set_var` being `unsafe` in Rust 2024.
- **Parts:** 0, 2, 6, 7, 12.

## D21. YAML 1.2 instead of YAML 1.1

- **Python:** PyYAML's `safe_load` implements YAML 1.1. `yes`, `no`, `on` and `off` are booleans, a duplicate key keeps the last value, and merge keys (`<<: *anchor`) are supported. Through D5 a boolean would render as `True`/`False`.
- **Choice:** fix (confirmed by the owner on 2026-11-28 while planning Part 3).
- **Rust:** `config.yaml` is parsed with `yaml-rust2`, which implements YAML 1.2:
  - `yes`, `no`, `on` and `off` are plain strings. Only `true`, `True`, `TRUE`, `false`, `False` and `FALSE` are booleans, and they become the lowercase strings `true` and `false` (D5).
  - Only `null` and `~` (and an empty value) count as missing. `Null` and `NULL` stay strings, so `code: NULL` is the code `NULL` (PyYAML: missing). The parsed tree no longer tells a quoted `'NULL'` from a plain one, so isanager cannot map them itself.
  - Integers become their decimal text (`0o17` becomes `15`, while `017` is the integer 17). Floats, and integers too large for 64 bits, keep their source text (`1.50` stays `1.50`).
  - A duplicate key in a mapping is a syntax error (exit 2, D4) instead of keeping the last value. The parser's message names the key in Rust debug form, for example `<path> is empty or malformed: String("code"): duplicated key in mapping at byte 32 line 3 column 5`.
  - A leading UTF-8 byte order mark is skipped, as in `isanager.ini` (D20) and in PyYAML.
  - Merge keys are not supported: `<<` is an ordinary key, which isanager ignores.
  - A value that does not match an explicit tag (`code: !!int x`) is a load error like a list or mapping (D5).
- **Why:** no maintained Rust YAML parser implements YAML 1.1 (`serde_yaml` is deprecated and archived by its author, and `serde_yml` has advisory RUSTSEC-2025-0068). `yaml-rust2` is pure Rust and maintained, and its untyped tree lets isanager report which service is broken (D5). The differences only touch unusual configs, and each one now fails loudly or keeps the text as written.
- **Parts:** 3.

## D22. Messages and decoding of captured execution

- **Python:** a missing env var in a path, a missing directory or a missing `docker` raise an uncaught exception with a traceback (D7). Output is decoded strictly in text mode, so bytes that are not valid in the locale encoding raise `UnicodeDecodeError` and abort the run.
- **Choice:** fix (confirmed by the owner on 2026-11-28 while planning Part 7a).
- **Rust:** when one of these fails a service (D7), one line is logged at error, without the service name (Part 8 adds `[<name>] command failed` at debug):
  - missing env var: the Part 6 text, `environment variable '<NAME>' is required, used in '<path>'`
  - resolved path missing or not a directory: `path not found: <resolved path>`, the same text as the `status` error row (Part 10a). The resolved path is the expanded path, joined to `base_dir` when it is relative and `base_dir` is set (D15)
  - the program cannot be started or its output cannot be read: `cannot run <program>: <OS error>`
- If reading the output fails part way, the lines collected so far are logged at error first (unless debug already showed them), as for a non zero exit.
- Attached execution (Part 7b) logs the same three messages. Its output goes straight to the terminal, so the rest of this entry does not apply to it.
- Output that is not UTF-8 is decoded lossily: invalid bytes become U+FFFD and the run continues.
- `\n`, `\r\n` and a lone `\r` all end a line, as with Python's universal newlines (parity, listed here because it is easy to miss).
- **Parts:** 7a, 7b, 10a.

## D23. No stdin for captured execution

- **Python:** `execute` lets the docker child inherit stdin while its stdout and stderr go to a pipe that is read line by line. Compose sees a terminal on stdin and asks `Volume "<name>" exists but doesn't match configuration in compose file. Recreate (data will be lost)?`. The question ends without a newline, so it is never shown, and docker waits for an answer: the run hangs with nothing on screen.
- **Choice:** fix (confirmed by the owner on 2026-11-28 after the Part 7a review).
- **Rust:**
  - Captured execution (Part 7a: `up`, `down`, `update`, `recreate`) gives the child an empty stdin (`/dev/null`). Attached execution (Part 7b, `logs`) still inherits the terminal.
  - With no terminal on stdin, Compose prints the question without a newline, reads nothing, answers no by itself and carries on: the old volume and its data are kept, the volume change is skipped, and the command exits 0. The question ends up glued to the next output line. Checked against the Compose source (`cmd/prompt/prompt.go`, `pkg/compose/reconcile.go`, where this volume question is the only prompt) and on Compose 5.8.1.
  - So the skip is not silent, every output line containing `(data will be lost)?` logs a warning shown whatever the level (like the `isanager.ini` warnings, D20): `docker asked "<question>" and the answer was no: run "<command>" yourself in <path> to answer it`. The service still counts as successful.
  - The detection relies on Compose's wording. If Compose rewords the question, the skip becomes silent again (shown only at debug), never a hang.
- **Parts:** 7a.

## D24. Ctrl+C while attached

- **Python:** `attach` lets the `KeyboardInterrupt` interrupt its wait for docker. `subprocess.run` then waits 0.25 s more and kills docker with SIGKILL, and `attach` returns success.
- **Choice:** fix (confirmed by the owner on 2026-11-28 while planning Part 7b).
- **Rust:** while attached, SIGINT only sets a flag in isanager. Docker gets the same SIGINT from the terminal, and isanager waits for it to exit by itself, so the shell prompt never comes back while docker is still writing. The run counts as a success whatever docker's exit status. A docker exit status of 130 without Ctrl+C reaching isanager is still a failure, as in Python.
  - A second Ctrl+C while docker still runs makes isanager exit at once with status 130 and leaves docker alone. It is the way out when docker never got the first SIGINT (for example `kill -INT` on isanager only) or hangs while stopping (added on 2026-11-28 after the Part 7b review, confirmed by the owner).
- **Parts:** 7b, 9.

## D25. Spawn errors, stdin and decoding in `status`

- **Python:** `service_status` runs `docker compose ps -a --format json` with `subprocess.run(capture_output=True, text=True)`. The child inherits stdin. A spawn failure (docker not on `PATH`, no permission on the folder) shows `str(OSError)` in the error row, e.g. `[Errno 2] No such file or directory: 'docker'`. Output that is not valid in the locale encoding raises `UnicodeDecodeError` in a worker thread, which aborts the run.
- **Choice:** fix (confirmed by the owner on 2026-11-28 while planning Part 10a).
- **Rust:**
  - A spawn failure shows `cannot run docker: <OS error>` in the error row, the same text `up`, `down`, `update`, `recreate` and `logs` log (D22), e.g. `cannot run docker: No such file or directory (os error 2)`.
  - The ps children get an empty stdin (`/dev/null`), like captured execution (D23). Up to 8 of them run at once, so none of them should compete for the terminal or wait for an answer.
  - stdout and stderr are decoded lossily (invalid bytes become U+FFFD), as in D22, so the row is never lost to an encoding error. `\r\n` and a lone `\r` become `\n`, as with Python's universal newlines (parity, listed because it is easy to miss).
  - If a worker thread cannot be started, Python's thread pool raises and aborts the run. Rust logs `cannot start a status thread: <OS error>` at debug and goes on with fewer threads. The calling thread always works too, so every service still gets its row (added on 2026-11-28 after the Part 10a review, confirmed by the owner).
- **Parts:** 10a.

## D26. Unreadable `docker compose ps` output

- **Python:** `parse_ps_output` returns whatever `json.loads` gives. Only invalid JSON (`ValueError`) becomes the `unreadable docker output` row, and nothing is logged. Valid JSON that is not an object (a bare number or `null` line, an array of numbers, an array line among JSON lines) passes and crashes `summarize` later with a traceback that aborts the run. So does a `Health` that is a non empty list or object on a running container, and a `Status` on the first running container that is a non zero number, `true`, or a non empty list or object (`null`, `0`, `false`, `[]` and `{}` become empty). Python's `json` also accepts some input that is not strict JSON. JSON lines are split with `splitlines`, which also cuts at U+0085 (NEL), U+2028, U+2029 and a few control characters: Go's encoder escapes all of them inside strings except NEL, so a NEL in a label or command makes the whole service unreadable.
- **Choice:** fix (confirmed by the owner on 2026-11-28 while planning Part 10b).
- **Rust:**
  - Every container entry must be a JSON object, otherwise the row is `unreadable docker output`.
  - JSON lines end only at `\n` and `\r` (so `\r\n` too). A raw NEL, U+2028 or U+2029 stays inside its string, and the other `splitlines` boundaries, which Go always escapes, do not split (added on 2026-11-28 after the Part 10b review, confirmed by the owner).
  - `State`, `Health` and `Status` that are missing, `null` or not a string count as empty. For `State` this is what Python does in effect. For `Health` it is too, except a non empty list or object, and for `Status` it replaces the crash.
  - The JSON is parsed with `serde_json`, which is stricter than Python's `json` on input Go's encoder (used by Compose) never prints: `NaN` and `Infinity`, numbers out of the `f64` range, escapes of lone UTF-16 surrogates and nesting deeper than 128 levels are unreadable. A duplicate key keeps its last value, as in Python.
  - When the output is unreadable, the parser's message is logged at debug under the service name, like a failing docker's stderr (Part 10a): `[<name>] <message>`. The message names the container that is wrong, counting array elements or non blank lines from 1: `[Gitea] container 7: expected value at column 1` for JSON lines, `[Gitea] expected value at line 3 column 5` for an array (located in the whole output), `[Gitea] container 2 is not a JSON object`. The row text is unchanged.
- **Why:** a single odd service must not abort `status` for every other service (as in D7 and Part 10a), and the debug line tells what docker printed wrong when Compose changes its output.
- **Parts:** 10b.

## D27. Write errors on the `status` table

- **Python:** `status` prints the table and flushes stdout. A `BrokenPipeError` (e.g. `isanager status | head -1`) is swallowed silently. Any other write error (e.g. a full disk when stdout is redirected to a file) is not caught and crashes with a traceback.
- **Choice:** fix (confirmed by the owner on 2026-11-28 while planning Part 10d).
- **Rust:**
  - A closed pipe while writing or flushing the table stays silent and does not change the exit code, as in Python.
  - Any other write error logs `cannot write the status table: <OS error>` at error, and the run exits 1 (D11). `status completed` is still logged at info.
- **Why:** a table that could not be written is the whole output of `status` lost, so it must not look like a success, while a reader that stops early is normal use.
- **Parts:** 10d, 11.

## D28. `$VAR` in paths and the resolved path of a missing folder

- **Python:** only `${VAR}` is expanded in a service path (`replace_env_vars`). `$VAR` stays literal. A missing folder is reported with the path as expanded and nothing else.
- **Choice:** fix (confirmed by the owner on 2026-11-29, with D15).
- **Rust:**
  - `$NAME` is expanded too, where `NAME` starts with an ASCII letter or `_` and goes on with ASCII letters, digits and `_`, as in the shell. `${NAME}` keeps its rules (any mix of letters, digits and `_`). A `$` that starts neither form stays literal (`$1`, `$-`, a trailing `$`). Values are never expanded again. A folder name that really contains `$name` now expands, which only matters for unusual names.
  - The same expansion applies to `[services] base_dir` (D15).
  - When the resolved folder does not exist or is not a directory, the error line keeps its text (`path not found: <path>`, D22) and a debug line adds `path not found: '<path as written>' resolved to <absolute path>`, followed by ` (relative to base_dir <dir>)` or ` (relative to the current directory <dir>)` for a relative path. A path that expands to nothing logs `path not found: '<path as written>' expands to an empty path` instead. In `status` it is prefixed with `[<name>]`, like the other per service debug lines.
- **Why:** `$VAR` is how most people write variables, and a wrong path is much easier to spot when the log shows exactly where isanager looked and why.
- **Parts:** 6, 7, 10a.

## D29. Service list outside the config dir

- **Python:** `config.yaml` is read from the current working directory (D1).
- **Choice:** fix (added on 2026-11-29 after the migration, confirmed by the owner).
- **Rust:**
  - `isanager.ini`, section `[services]`, key `config_file`: the full path of the service list, with any file name. It is expanded like a service path (`${VAR}` and `$VAR`, D28) and must then be absolute. An empty value means not set. A relative value prints `invalid config_file '<value>' in <path to isanager.ini>: must be an absolute path`, and a variable that is not set prints `<the D22 missing variable text> in <path to isanager.ini>`. Both exit 2. Without the key, the service list is `config.yaml` in the config dir, as before.
  - A `config_file` that does not exist or cannot be read gives the D4 messages with its path, and exits 2.
  - Where a relative service path starts: `base_dir` when it is set (D15), otherwise the folder holding a `config_file` set in `isanager.ini`, otherwise the current directory. Absolute paths are used as they are.
  - At debug, `config_file: <path>` is logged when it is set, and `base_dir: <dir>` gets ` (folder of config_file)` when it comes from `config_file`. The per service D28 line says `relative to base_dir <dir>` in both cases.
  - The folder is the parent of the path as written, symlinks are not followed. A `config_file` that is a symlink into another folder therefore anchors relative paths next to the symlink.
- **Why:** the owner keeps the service list in the repo that holds the services, so a new service and its isanager entry are committed together. Starting relative paths next to that file makes the entries short and lets the repo be cloned anywhere.
- **Parts:** 2, 3.

## D30. Start and stop order by `priority`

- **Python:** services run in config order with `-a`, and in command line order (then config order) with codes or `-g` (Part 5). There is no way to start databases or a reverse proxy before the services that need them.
- **Choice:** fix (added on 2026-11-29 after the migration, confirmed by the owner).
- **Rust:**
  - Each service in `config.yaml` may have `priority`, an integer (negative allowed). Absent or `null` means no priority. Any other value is a load error, `<path>: service <n> \`priority\` must be an integer`, exit 2. A disabled service's `priority` is not checked (D32).
  - After target resolution (Part 5), `up`, `update` and `recreate` run in ascending priority, then the services without one. `down` runs in the reverse rule: the services without a priority first, then descending priority, so whatever starts first stops last.
  - It applies to every run of these commands, whether the services come from `-a`, `-g` or codes on the command line. Services with the same priority (or none) keep the order resolution gave them. `status` keeps config order, and `logs` runs one service.
  - The summary line (D10) lists failures in the new run order. `update` still prunes once at the end (D9).
  - At debug, `run order: <names>` is logged when more than one service runs.
- **Why:** the owner wants databases and traefik up before the services that use them, and stopping them last avoids errors from services that lose their dependencies while shutting down.
- **Parts:** 3, 5, 8.

## D31. `self-update`

- **Python:** no way to update itself. The README function ran the repository's code, so updating meant `git pull`.
- **Choice:** fix (added on 2026-11-29 after the migration, confirmed by the owner).
- **Rust:**
  - `isanager self-update` is a command like `up`. It runs right after the command line is parsed, before `isanager.ini` and `config.yaml` are read, so it works without a config dir and the same under `sudo`. Targets, `-g`, `-a` or `-f` with it print `self-update takes no targets or flags`, exit 2.
  - It asks GitHub for the latest release of the repository in `Cargo.toml` (`curl -fsSL https://api.github.com/repos/<owner>/<repo>/releases/latest`, `tag_name`). A version that is not newer than the running one (numeric `major.minor.patch`) prints `isanager <version> is up to date`, exit 0.
  - Otherwise, in a fresh private temp dir (random name, mode 0700, created by `tempfile`, never an existing path, so another local user cannot swap the files in a shared `/tmp`) that is removed afterwards, it downloads the tarball and its `.sha256` with `curl`, checks it with `sha256sum -c` and unpacks it with `tar`, then copies the binary next to the running one as `.<name>.new`, makes it executable and renames it over the running binary. It prints `isanager updated from <old> to <new>`, exit 0.
  - Any failing step prints `self-update failed: <step>: <first line of the tool's stderr, or the OS error>` (a missing tool: `cannot run <tool>: <OS error>`, as in D22), exit 1. A binary it cannot replace prints `cannot replace <path>: <OS error>, run: sudo isanager self-update`, exit 1. It never calls `sudo` itself. Only `x86_64` has a release binary: other architectures print `no release binary for <arch>, build from source`, exit 1.
  - Messages go to stdout (success) and stderr (errors) without the logger, which is set up from `isanager.ini`.
- **Why:** the owner installs every release by hand on the server. Shelling out to `curl`, `tar` and `sha256sum` keeps the binary free of an HTTP and TLS stack, like the docker commands, and the tests use a fake `curl`. The checksum comes from the same release, so it guards against a broken download, not against a compromised release.
- **Parts:** 1, 11, 12.

## D32. Disabled services

- **Python:** a service can only be switched off by removing or commenting out its entry.
- **Choice:** fix (added on 2026-11-29 after the migration, confirmed by the owner).
- **Rust:**
  - A service with `disabled: true` is removed while `config.yaml` is loaded, before validation (Part 4), target resolution (Part 5) and priority ordering (D30). Every command except `check-disabled` (D33) behaves as if the entry were not in the file: `-a`, `-g` and `status` skip it, naming its code gives `Service code '<code>' does not exist`, a group with only disabled services gives `Service group '<group>' does not exist`, and a config where every service is disabled gives ``Config `services` are required``.
  - `disabled` must be a boolean (YAML 1.2: `true`, `false` and their capitalised forms, D21). Absent and `null` mean `false`. Any other value is a load error, ``<path>: service <n> `disabled` must be true or false``, exit 2.
  - The other fields of a disabled entry are read leniently: a list, a mapping or an invalid `priority` becomes missing instead of a load error. Without `name` and `code` its display name is `service <n>`. The entry itself must still be a mapping.
  - Positions in load errors count every entry, disabled ones included.
  - At debug, `ignoring disabled service <name>` is logged for each disabled entry.
- **Why:** the owner keeps switched off services in the file so they are easy to bring back, and "not in the file" is the simplest rule to predict.
- **Parts:** 3, 4, 5.

## D33. `check-disabled`

- **Python:** no equivalent.
- **Choice:** fix (added on 2026-11-29 after the migration, confirmed by the owner).
- **Rust:**
  - `isanager check-disabled` loads `isanager.ini` and `config.yaml` like any command, then runs before validation, so a config where every service is disabled is fine. Targets, `-g`, `-a` or `-f` log `check-disabled takes no targets or flags` at error, exit 2.
  - Without disabled services it prints `no disabled services`, exit 0.
  - Otherwise it runs the `status` collection (Part 10a, D25, D26) on the disabled services only, prints the same table (Part 10d, colours and `NO_COLOR`, D27 for write errors), then one line: `no disabled service is running`, `1 disabled service is running: <name>` or `<n> disabled services are running: <names>`, followed by `, <n> could not be checked: <names>` when some rows are errors. A service runs when its `status` state is `up` or `restarting` (Part 10c).
  - It exits 0 when no disabled service runs and every state was read, 1 otherwise, so it can be used from cron or scripts.
- **Why:** disabling a service does not stop it (D32), so a service disabled while running would keep running unnoticed.
- **Parts:** 10.

## D34. `suspend` and `resume`

- **Python:** no equivalent. The owner stopped everything with `down -a` before a reboot and had to remember what to start again.
- **Choice:** fix (added on 2026-11-29 after the migration, confirmed by the owner).
- **Rust:**
  - Both commands load `isanager.ini` and `config.yaml` and use the enabled services only (D32). Targets, `-g`, `-a` or `-f` log `<command> takes no targets or flags` at error, exit 2. Of the validation rules (Part 4) they apply the ones about the config alone (at least one service, each with a `code` and a `path`), so a running service without a code can never be stopped without being saved.
  - The list lives in the state dir: `$XDG_STATE_HOME/isanager` when it is set, non empty and absolute, otherwise `$HOME/.local/state/isanager`. Neither: `cannot find the state directory: set XDG_STATE_HOME or HOME`, exit 2. The file is `suspended`, plain text, one service code per line. Besides `self-update` replacing the binary (D31), it is the only file isanager writes (Python wrote none).
  - `suspend` reads every service's state with the `status` collection (Part 10a). Running means `up` or `restarting` (Part 10c), as in `check-disabled` (D33). A state that cannot be read logs `cannot read the state of <name>, it is not saved` as a warning shown whatever the level, and the run exits 1.
  - When nothing runs, `suspend` warns `nothing is running: the saved list is kept and nothing is stopped`, writes nothing and stops nothing (exit 0, or 1 after an unreadable state). Otherwise it replaces the list with the running codes, written to a temp file and renamed so it is never half written (`cannot save <path>: <OS error>` stops before anything is stopped, exit 1), prints `saved <n> running services: <names>`, then runs `down` on every enabled service in the `down` order of D30, with the summary line of D10.
  - `resume` without a list prints `nothing to resume`, exit 0. Otherwise it matches the saved codes to the enabled services like targets: case insensitively (D5), and a code shared by several services names all of them, each once (D14). A code that matches none logs `<code> from the saved list is not in config.yaml or is disabled, skipped` as a warning. It runs `up` on the matches in the `up` order of D30, with the summary line, then deletes the list, or rewrites it with only the services that failed, so another `resume` retries them (exit 1). When every saved code was skipped it prints `nothing to resume` and deletes the list.
- **Why:** after a reboot the owner wants back exactly what was running, not every service in the file. Refusing to overwrite the list when nothing runs keeps a second `suspend` from losing it, and replacing it otherwise avoids merging a stale list with services started by hand since.
- **Parts:** 8, 10.

## D35. Rebuilding locally built images on `update`

- **Python:** no equivalent. `update` only pulls, so a service whose image is built from a Dockerfile (`build:` in compose) is never rebuilt from a new base image.
- **Choice:** fix (added on 2026-12-18 after the migration, requested by the owner).
- **Rust:**
  - Each service in `config.yaml` may have `build`, a boolean (YAML 1.2, D21). Absent and `null` mean `false`, so existing entries are unchanged. Any other value is a load error, ``<path>: service <n> `build` must be true or false``, exit 2. A disabled service's `build` is not checked (D32).
  - For a service with `build: true`, `update` runs `docker compose pull`, then `docker compose build --pull --no-cache`, then `docker compose up -d --force-recreate`, each only when the previous step succeeded (D8). A failed build fails the service like a failed pull: its recreate is skipped, it is listed in the summary (D10) and the next service runs (D7). The stack is recreated once, after both pull and build.
  - Docker output, logging, priority order (D30) and the single `docker image prune -f` at the end (D9) are as for any `update`.
  - `up` and `recreate` never build: they use whatever image is there, as compose does with `pull_policy: build`.
- **Why:** with `build:` and `pull_policy: build` in compose, `pull` skips the built services and the recreate rebuilds them from the layer cache, so a base image pushed again under the same tag (security fixes) never arrives. `--pull` fetches the base images again and `--no-cache` makes sure every layer is rebuilt on top of them. Keeping it out of `recreate` keeps that command fast and free of network access.
- **Parts:** 3, 8.
