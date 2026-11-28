# isanager Rust migration: what has to be migrated

This is the inventory of everything the Python implementation does, split into parts that can be built and verified one at a time. It describes **behaviour**, not Rust design. Crate choices, module layout, error handling style, test strategy and tooling rules are up to the implementing agent.

The Python code in `../isanager` (mainly `src/isanager/` and `tests/`) is the reference. When this document and the code disagree, the code wins, and the disagreement should be reported.

Each part lists:

- **Behaviour** that must be reproduced.
- **Edge cases** that are easy to miss.
- **Decision** items where the Python behaviour is a known bug or quirk (most come from the README TODO list). The agent should pick "keep for parity" or "fix", and record the choice.
- **Acceptance** pointing at existing Python tests that should have a Rust equivalent.

Suggested build order is the order of the parts. Parts 1 to 6 are pure logic and fully testable without Docker. Parts 7 to 10 touch processes.

---

## Part 0. Global facts

- Linux only. Shells out to the `docker` binary (`docker compose ...` and `docker image prune`). No Docker API/socket usage.
- Single process, no state, no daemon, no files written.
- Both `.env` and `config.yaml` are read **relative to the current working directory**, not relative to the binary (Rust: config dir, D1, and `isanager.ini` instead of `.env`, D20). The README shell function `pushd`es into the repo for this reason.
  - **Decision:** keep CWD lookup, or look somewhere stable (next to binary, `$XDG_CONFIG_HOME/isanager/`, a `--config` flag, an env var). Whatever is chosen must be documented in Part 12.
- Process exit code is **always 0** in Python, even on validation failure or failed docker commands (see Part 11).

---

## Part 1. CLI argument parsing

Source: `Config.load_args` in `src/isanager/config.py`.

**Behaviour**

- Positional `command`, one of: `up`, `down`, `update`, `recreate`, `logs`, `status`. Case sensitive at parse time (argparse `choices`), so `UP` is rejected.
- Positional `targets`, zero or more strings.
- Flags, all boolean, all default `false`:
  - `-g` / `--group` (targets are group names, not service codes)
  - `-a` / `--all` (all services)
  - `-f` / `--follow` (only meaningful for `logs`)
- Each flag also has a negated long form because of `BooleanOptionalAction`: `--no-group`, `--no-all`, `--no-follow`. Last one wins.
- Flags may appear before or after the positionals (`up -g grp`, `up grp -g`). Python rejects a target that follows a flag placed after earlier targets (`up a -g b` gives `unrecognized arguments: b`); Rust accepts it (DECISIONS.md D17).
- Repeated flags are accepted (`-g -g`), and a target that looks like a negative number (`-1`) is a positional, not an option.
- After parsing, `command` and every target are **lowercased** (`Config.__init__`).
- `-h` / `--help` prints usage with description `Manage your docker compose services` and per argument help texts (see source for exact strings).

**Edge cases**

- A parse error (unknown command, unknown flag, no args at all) or `-h` does **not** exit directly. argparse prints its message, `SystemExit` is caught, `load_args` returns an empty dict, so `command` becomes `None` and validation then logs `Command is required`. The test suite relies on this: `["-g", "-a"]`, `["-g"]`, `["-a"]` and `[]` all produce `command: None`, `is_group: False`, `is_all: False`.
- **Decision:** `-h` currently prints help and then also logs an error. A Rust CLI library will naturally exit 0 after help. That is almost certainly the desired behaviour, but note the change.

**Acceptance:** `test_config_to_dict` in `tests/test_config.py` (the arg half of it).

---

## Part 2. `.env` loading and logging setup

Sources: `config.load_env`, `src/isanager/logs.py`, start of `main()`.

> **Rust:** `.env` and `LOG_LEVEL` are replaced by `isanager.ini` in the config dir (DECISIONS.md D20). The Python behaviour below stays as the reference.

**Behaviour**

- If `.env` exists in CWD, load it into the **process environment** (python-dotenv semantics). Missing file is not an error.
- python-dotenv does **not override** variables already set in the real environment.
- Because the values land in the process environment, they are visible to (a) `${VAR}` expansion in service paths (Part 6) and (b) every `docker` child process, which inherits the environment. Both must keep working.
- `LOG_LEVEL` read after `.env` is loaded. Values `error` (default when unset), `warning`, `info`, `debug`. Exact lowercase match.
- Any other value raises `ValueError` and crashes at startup.
- Log lines go to **stderr** with format `%(asctime)s - %(name)s - %(levelname)s - %(message)s`, e.g. `2026-11-28 10:00:00,123 - src.isanager.manager - ERROR - ...`. `name` is the Python module.
- Messages logged in `main()`: `isanager started` (info), `.env loaded` / `.env not found` (debug), `configuration loaded`, `arguments loaded`, `isanager finished` (debug).

**Edge cases**

- dotenv syntax features used in practice: `KEY=value`, comments, quotes. Pick a crate that matches python-dotenv closely enough.
- **Decision:** invalid `LOG_LEVEL` crashes with a traceback today. Rust should at least fail with a clear message. Exact log format/timestamp and logger "name" do not need byte parity, but levels and stderr destination should match.

**Acceptance:** none in Python. Worth adding tests for level mapping and invalid values.

---

## Part 3. `config.yaml` loading and service data model

Sources: `Config.load_configs`, `Config.load`.

**Behaviour**

- Read `config.yaml` from CWD and parse YAML. Top level must be a mapping. Only the `services` key is used, other keys are ignored.
- `services` is a list of mappings with:
  - `code` (required)
  - `path` (required, may contain `${VAR}`, see Part 6)
  - `name` (optional, defaults to `code`, filled during validation)
  - `group` (optional)
  - Unknown keys are ignored.
- Missing file logs `config.yaml not found`. Non-mapping top level (empty file, list, scalar) logs `config.yaml is empty or malformed`.
- Missing `services` key is treated as an empty list.

**Edge cases**

- YAML scalars are not guaranteed to be strings. `code: 2024`, `group: 1`, `name: 7` arrive as integers. They must still render in the status table as `2024`, `1`, `7` (see `test_render_table_non_string_values`). Booleans/floats are possible too.
- Because targets from the CLI are strings, an integer `code`/`group` can never be matched by a target today (only `-a` or plain `status` reach it). Similarly, codes/groups containing uppercase letters can never be matched because targets are lowercased but config values are not.
- **Decision (known bug, README TODO):** when `config.yaml` is missing or malformed, `load_configs` returns `None` and `Config.load` crashes with `AttributeError` on `.get("services")`. Rust should report the error and stop cleanly.
- **Decision:** whether to normalise `code`/`group`/`name` to strings at load time (fixes the integer matching quirk), and whether to compare case insensitively on both sides (fixes the uppercase quirk). Either is a behaviour change, so record it.
- **Decision:** whether a service that is not a mapping, or has a non scalar `code`/`path`, is a load error. Python would crash later with an `AttributeError`.

**Acceptance:** `test_config_to_dict` cases with `{}` and `{'services': []}` (both yield an empty service list).

---

## Part 4. Validation (`verify`) and normalisation

Source: `Config.verify`, `Config.lists_all_by_default`.

**Behaviour.** Checks run in this exact order. The first failure logs its message at error level and validation fails (Python: `main()` returns, nothing runs).

| # | Condition that fails | Message |
|---|---|---|
| 1 | `command` is missing | `Command is required` |
| 2 | `command == logs` and (`-g` or `-a` or number of targets != 1) | `Logs only works with a single service` |
| 3 | `-f` with a command other than `logs` | `Follow can only be used with logs` |
| 4 | no targets, no `-a`, and not "status lists all by default" | `Target is required` |
| 5 | targets given together with `-a` | `Is all cannot be used with target` |
| 6 | `-g` together with `-a` | `Is group and is all together are not allowed` |
| 7 | `services` empty | ``Config `services` are required`` |
| 8 | any service without `code` | ``Service `code` is required`` |
| 9 | any service without `path` | ``Service `path` is required`` |
| 10 | (not `-a`) a target not found among service `code`s, or among `group`s with `-g` | `Service code '<t>' does not exist` / `Service group '<t>' does not exist` |

- "Status lists all by default" means `command == status`, zero targets, and no `-g`. So `status` alone is valid, `status -a` is valid, `status -g` (no targets) is **invalid** (rule 4).
- Normalisation happening inside the loop of rules 8 and 9: a service without `name` gets `name = code`. This mutates the service.

**Edge cases**

- Order matters for which message appears. Example: `update abc -g -a` fails at rule 5, not 6.
- Rule 8/9 loop fills `name` for earlier services even if a later service fails. Irrelevant in practice since the run stops.
- **Decision (README TODO):** move the `name` defaulting out of validation into load time so validation is pure. Recommended for Rust, since it falls out naturally from a typed model.

**Acceptance:** all cases of `test_config_verify` in `tests/test_config.py` (35 cases). Port them as a table.

---

## Part 5. Target resolution

Source: `Config.get_targets`.

**Behaviour**

- If `-a`, or "status lists all by default": return all services in config order.
- Otherwise match each target, in the order given on the command line, against `code` (or `group` with `-g`). For each target, append every matching service in config order. A service already in the result is not added again.
- Result order example with services `abc(g1)`, `def(g1)`, `ghi(g2)`:
  - `update ghi abc` gives `ghi, abc`
  - `update abc abc` gives `abc`
  - `up g2 g1 -g` gives `ghi, abc, def`
  - `up g1 g1 -g` gives `abc, def`

**Edge cases**

- Python dedups by dict equality, so two services with identical fields would collapse into one. Dedup by identity/index in Rust is fine and arguably more correct.

**Acceptance:** `test_config_get_targets` (9 cases).

---

## Part 6. `${VAR}` expansion in service paths

Source: `src/isanager/helpers.py`.

**Behaviour**

- Replace every `${NAME}` where `NAME` matches `[a-zA-Z0-9_]+` with the value of that environment variable (including values that came from `.env`; in Rust only the process environment, DECISIONS.md D20).
- `$NAME` without braces, `${NAME:-default}` and anything else is left untouched (it does not match the pattern, so it stays literal).
- An env var set to the empty string is valid and expands to `""`.
- A missing variable raises an error carrying the variable name, with message `environment variable 'NAME' is required, used in '<original path>'`.

**Edge cases**

- `status` needs the variable name separately to print `missing env var NAME` (Part 10). Keep the name accessible on the error.
- No tilde expansion, no recursive expansion (a value containing `${X}` is not expanded again).

**Acceptance:** `tests/test_helpers.py` (2 tests). The README TODO also asks for tests for multiple vars and no match. Add them.

---

## Part 7. Process execution primitives

Source: `execute()` and `attach()` in `src/isanager/manager.py`.

There are two ways of running docker, and the difference is user visible.

### 7a. `execute(path, cmd)`: captured, used by up/down/update/recreate

- Expand `path` (Part 6), then spawn `cmd` with that directory as CWD.
- stdout and stderr are **merged** into one pipe and read line by line as they arrive (streamed, not collected at the end).
- Each line is right trimmed, empty lines are dropped, each remaining line is logged at **debug** as it arrives.
- Success means exit code 0.
- On failure, if debug logging is **not** enabled and there was output, log the whole collected output joined by newlines as a single **error** entry. (With debug enabled it was already logged line by line, so it is not repeated.)
- Nothing is printed to stdout. With the default level `error`, a successful run is completely silent.

### 7b. `attach(path, cmd)`: interactive, used by logs

- Expand `path`, spawn `cmd` with inherited stdin/stdout/stderr so Docker writes straight to the terminal (keeps colours, supports `-f` following).
- Success means exit code 0.
- Ctrl+C while attached counts as **success** (Python catches `KeyboardInterrupt` and returns `True`).

**Edge cases**

- On Ctrl+C, SIGINT goes to the whole foreground process group, so docker receives it too and stops. The Rust parent must not die before the child, otherwise the shell prompt returns while docker is still writing. Typical approach: ignore or handle SIGINT in the parent while the child runs, then wait for the child.
- In Python these raise uncaught exceptions and **abort the whole run** (not only the current service): missing env var in the path, path not existing, `docker` not on PATH. CLAUDE.md says a missing env var "aborts that service", but the code actually aborts the loop.
  - **Decision (README TODO):** catch these per service, log an error, continue with the next service. Strongly recommended.

**Acceptance:** no Python tests exist (`manager.py` is untested). The agent should design a seam so the command runner can be faked, then test the logic of 7a (merge, trimming, debug vs error logging).

---

## Part 8. Commands `up`, `down`, `recreate`, `update`

Source: `up`, `down`, `recreate`, `update` in `src/isanager/manager.py`.

**Behaviour.** For each resolved target (Part 5), sequentially, in order:

| Command | Docker invocations (in the service `path`) |
|---|---|
| `up` | `docker compose up -d` |
| `down` | `docker compose down` |
| `recreate` | `docker compose up -d --force-recreate` |
| `update` | `docker compose pull`, then `docker compose up -d --force-recreate`, then `docker image prune -f` |

- All via `execute` (Part 7a).
- Logging per command: info `<command> started` / `<command> completed`. Per service, debug `[<name>] running command` and then `[<name>] command run successfully` or `[<name>] command failed`.
- A failing service does not stop the loop. The next service still runs.
- `update`: all three invocations always run, even if `pull` fails. Overall service success is the AND of the three.

**Edge cases**

- `docker image prune -f` is global, not per project, and runs once **per service** in `update`. With `update -a` on 10 services it runs 10 times.
- `pull` output is streamed line by line (Part 7a), which matters because pulls are slow.
- **Decision (README TODO):** in `update`, skip `up --force-recreate` and `prune` when `pull` fails.
- **Decision (README TODO):** print a one line summary at the end of multi service runs, e.g. `3 ok, 2 failed: foo, bar`.
- **Decision:** whether to run `prune` once after all services instead of per service.

**Acceptance:** none in Python. Testable via the fake runner from Part 7: assert the exact argv and CWD sequence per command, and that failures continue the loop.

---

## Part 9. Command `logs`

Source: `logs` in `src/isanager/manager.py`.

**Behaviour**

- Exactly one target, guaranteed by validation (Part 4 rule 2).
- Runs `docker compose logs`, plus `-f` when `--follow` is set, via `attach` (Part 7b).
- Same info/debug log lines as Part 8.

**Acceptance:** fake runner test asserting argv with and without `-f`.

---

## Part 10. Command `status`

Sources: `status` and `service_status` in `src/isanager/manager.py`, all of `src/isanager/status.py`.

This is the largest part. It splits cleanly into four sub parts.

### 10a. Per service collection (`service_status`)

For each resolved target produce a row with `name`, `group` and either a summary (10c) or `state = error` plus an `error` message. **It never aborts.** Every failure becomes an error row:

| Situation | `error` text |
|---|---|
| missing env var in path | `missing env var <NAME>` |
| expanded path is not a directory | `path not found: <expanded path>` |
| spawning fails (docker not on PATH, permission denied on the folder, ...) | the OS error text |
| docker exits non zero | first line of trimmed stderr, or `docker compose ps failed` if stderr is empty. Full stderr logged at debug as `[<name>] <stderr>` |
| stdout not parseable (10b) | `unreadable docker output` |

- Command: `docker compose ps -a --format json`, CWD = expanded path, stdout and stderr captured **separately** (unlike Part 7a).
- Runs services **in parallel, max 8 at a time**. Output rows keep the **target order**, not completion order.

### 10b. Parsing `docker compose ps --format json` (`parse_ps_output`)

- Trim stdout. Empty means zero containers.
- If it starts with `[`, parse as a single JSON array (Compose before 2.21).
- Otherwise parse as JSON lines, one object per non blank line (Compose 2.21 and later).
- Invalid JSON is an error (becomes `unreadable docker output`).
- Fields used per container: `State`, `Health`, `Status`. Missing fields are treated as empty.
- **Edge case:** valid JSON that is not an object (e.g. a bare number line) crashes Python later. Rust should treat it as unreadable output.

### 10c. Summarising containers (`summarize`)

- `running` = containers with `State == "running"`.
- `state`:
  - `up` if at least one container is running
  - else `restarting` if any container has `State == "restarting"`
  - else `down` (this includes zero containers)
- `health`, looking **only at running containers** and ignoring empty values: `unhealthy` if any is unhealthy, else `starting` if any is starting, else `healthy` if any is healthy, else empty.
- `running` count, `total` count (all containers, including stopped).
- `uptime`: from the **first** running container's `Status`. Remove a trailing parenthesised part with surrounding whitespace (regex `\s*\(.*\)\s*$`), then remove a leading `Up` plus whitespace. `Up 3 days (healthy)` gives `3 days`. Empty if nothing runs.

### 10d. Rendering the table (`render_table`) and output

- Headers: `NAME  GROUP  STATUS  HEALTH  CONTAINERS  UPTIME`.
- Normal row cells: name, group, state, health, `running/total`, uptime.
- Error row cells: name, group, `error`, error message (the message sits in the HEALTH column position and is the last cell).
- Name and group are stringified (YAML integers, see Part 3). Missing group renders as `-`.
- Column widths = max of header width and cell widths. **Error rows only contribute to the first 3 columns**, so a long error message does not widen HEALTH.
- Every cell except the **last cell of that row** is left padded to its column width. Cells joined by two spaces. Each line right trimmed (no trailing whitespace).
- Widths are measured on plain text before colouring (Python `len`, i.e. code points). **Decision:** match code point counting, or use display width for wide characters.
- Colours, only when enabled:
  - Header line wrapped in bold (`\x1b[1m` ... `\x1b[0m`).
  - Only cells in columns 3 and 4 (STATUS and HEALTH positions) are coloured, based on their **value**: `up` and `healthy` green `\x1b[32m`, `down` and `unhealthy` red `\x1b[31m`, `restarting`, `error` and `starting` yellow `\x1b[33m`. Reset `\x1b[0m`. The colour wraps the **padded** cell.
  - Name and other columns are never coloured.
- Colours enabled only when stdout is a TTY **and** `NO_COLOR` is unset or empty (Python checks truthiness, so `NO_COLOR=` with an empty value still allows colour).
- Output printed to stdout followed by newline.
- If stdout is a closed pipe (e.g. `isanager status | head -1`), the broken pipe is swallowed silently. No panic, no error message. Rust ignores SIGPIPE by default, so writes return `EPIPE` and `println!` would panic. This needs explicit handling.

**Acceptance:** all of `tests/test_status.py` (`parse_ps_output` 6 + 1 cases, `summarize` 10 cases, 4 `render_table` tests). These are pure functions, so port them first within this part.

---

## Part 11. Entry point, dispatch and exit codes

Source: `src/isanager/main.py`, root `main.py`.

**Behaviour**

1. Load `.env` (Part 2). Rust parses the CLI first, then reads `isanager.ini` (DECISIONS.md D3, D20).
2. Set up logging (Part 2).
3. Parse args and load config (Parts 1 and 3).
4. Validate (Part 4). On failure stop.
5. Dispatch on command (Parts 8 to 10). For `status`, pass the real stdout to `commands::status::run`, with colour from `use_color(stdout().is_terminal(), var_os("NO_COLOR"))` (Part 10d). Add end to end tests for `NO_COLOR` and for a closed pipe (`status | head -1`: silent, exit code unchanged, DECISIONS.md D27).
6. Unknown command logs `unknown command '<cmd>'`. Unreachable in practice since the CLI restricts choices.

**Decision (README TODO):** exit code. Python always exits 0. Recommended: non zero on validation failure, config load failure, and when any service command failed. Define the codes and document them.

---

## Part 12. Packaging, docs and repo hygiene

None of this is code logic, but it is part of "done". The Rust code lives in its own repo, so there is no Python code to remove here. The Python repo stays untouched as the reference until Part 13.

- **Installation.** `cargo install --path .` (or a release binary) replaces the README `isanager()` shell function (`pushd`, venv activate, `python main.py`). The Python README TODO items about `pyproject.toml` entry points and `src.isanager.*` imports become obsolete. This only works cleanly if the config location decision in Part 0 is resolved.
- **README.md.** Replace the work in progress note with real docs: what the tool does, install, configuration (env list, `config.yaml` fields, `${VAR}` expansion), commands with examples, compatibility, and the Python TODO items that the decisions did not resolve. Port the content from `../isanager/README.md`.
- **CLAUDE.md.** Make sure it describes the finished project, not the migration in progress.
- **`isanager.ini.example`, `config.yaml.example`.** Not in this repo yet. Copy `config.yaml.example` from `../isanager` and adjust it if a decision changed a format or location. `.env.example` becomes `isanager.ini.example` (DECISIONS.md D20).
- **Absolute service paths.** Until DECISIONS.md D15 is resolved, a relative `path` resolves against the directory isanager is run from, not the config dir. The README and `config.yaml.example` must use absolute paths (or `${VAR}` that expands to one) in every example and explicitly recommend them.
- **`.editorconfig`.** Copy from `../isanager` and add Rust settings if wanted.
- **Release workflow.** Added by the user (copied from another project). Check that it builds the `isanager` binary.
  - **Done in Part 12:** `release.yml`, `release-plz.yml` and `.github/release-plz.toml` adapted from `../isamedia` (Linux x86_64 only, pinned toolchain). The owner chose to keep both disabled (`workflow_dispatch` only) until the migration is finished. The release build and packaging steps were run locally, the workflows themselves were not. Enabling and testing them is step 12 of Part 13.
- **LICENSE.** Already present (GPL-3.0). Unchanged.

---

## Part 13. After the migration: switch over and rename

**This part is not done by the per part workflow.** Most steps are manual. The agent only does the steps marked *(agent)*, and only when asked. Do the steps in this order.

Before archiving the Python repo:

1. *(you)* Parity check on your real setup. Run `status` with both versions and compare the output. Run `up`, `down` and `recreate` on a service you can afford to restart.
2. *(you)* Switch over. Install the Rust binary, move `.env` and `config.yaml` to the location chosen in `DECISIONS.md`, remove the `isanager()` function from `.zshrc` / `.bashrc`, open a new shell, and check with `type isanager` that it now points to the binary.
3. *(you, or agent in `../isanager`)* Add a notice at the top of the Python README saying it is archived and replaced, with a link to the Rust repo. Push it **before** archiving, because an archived repo is read only.

On GitHub:

4. *(you)* Rename the Python repo from `isanager` to e.g. `isanager-python`, then archive it (Settings > General > Danger Zone).
5. *(you)* Rename `isanager-v2` to `isanager`. Once the name is reused, old `isanager` URLs stop redirecting to the Python repo and open the Rust one.
6. *(you)* Check that branch protection and Actions still work on the renamed repo, e.g. by re-running CI on `main`.

Locally:

7. *(you)* Point the remote at the new name: `git remote set-url origin git@github.com:isama92/isanager.git`. If you keep the Python clone, update its remote too.
8. *(you)* Rename the folders: `~/Dev/isanager` to `~/Dev/isanager-python` (or delete it together with its venv), then `~/Dev/isanager-rust` to `~/Dev/isanager`. Claude Code keeps session history per folder path, so `/resume` will not list the `isanager-rust` sessions after this.
9. *(agent)* Clean the Claude setup: remove `additionalDirectories` and every `../isanager` entry from `.claude/settings.json`, and remove the references to `../isanager` and the Python reference from `CLAUDE.md`.
10. *(agent)* Replace every `isanager-v2` link (README, `Cargo.toml` `repository`, release workflow, badges). Find them with `grep -rn isanager-v2`.
11. *(agent)* Clean up the migration docs: delete `RUST_MIGRATION.md` (it stays in git history), and keep `DECISIONS.md` as e.g. `docs/decisions.md`, since it explains where the Rust version behaves differently from the Python one. Remove the work in progress note from the README if it is still there.

Releases:

12. *(you, then agent)* Enable and test the release workflows (written but disabled in Part 12). You add the `RELEASE_PLZ_TOKEN` secret (a PAT or App token, so the release it creates triggers `release.yml`). The agent then uncomments the `push` trigger in `release-plz.yml` and the `release` trigger in `release.yml`, removes `publish = false` from `Cargo.toml` (release-plz only tags publishable crates, `.github/release-plz.toml` still blocks crates.io) and in the same change adds a `[[licenses.exceptions]]` entry for `isanager` with `GPL-3.0-or-later` to `deny.toml` (the crate is then no longer private, so cargo-deny checks its own licence and the required check fails without it; adding it earlier only produces an unused exception warning), updates `CLAUDE.md`, and from then on squash merge titles follow Conventional Commits. Test with a first `v0.1.0` release and check that the tarball and its `.sha256` are attached.

---

## Checklist

Pure logic, no Docker needed:

- [x] Part 1. CLI parsing (`-g/-a/-f` and `--no-*`, lowercasing, parse error leading to "no command")
- [x] Part 2. `.env` loading (no override, feeds expansion and child env) and `LOG_LEVEL` logging to stderr (replaced by `isanager.ini`, DECISIONS.md D20)
- [x] Part 3. `config.yaml` loading and service model (non string scalars, missing file handling)
- [x] Part 4. Validation, 10 ordered rules, `name` defaulting
- [x] Part 5. Target resolution (CLI order, dedup, status lists all)
- [x] Part 6. `${VAR}` expansion with named missing var error

Process and output:

- [x] Part 7a. Captured execution (merged streams, streamed debug lines, error dump on failure)
- [x] Part 7b. Attached execution (inherited stdio, Ctrl+C is success, wait for child)
- [x] Part 8. `up`, `down`, `recreate`, `update` (continue on failure, `update` = 3 steps)
- [x] Part 9. `logs` with optional `-f`
- [x] Part 10a. `status` collection, parallel (max 8), order preserved, never aborts
- [x] Part 10b. ps JSON parsing (array and JSON lines)
- [x] Part 10c. Summary rules (state, health, counts, uptime)
- [x] Part 10d. Table rendering, colours, TTY and `NO_COLOR`, broken pipe
- [x] Part 11. Entry point, dispatch, exit codes
- [x] Part 12. Packaging, docs, cleanup (release workflows disabled until Part 13 step 12)

After the migration (manual, see Part 13, not part of the per part workflow):

- [ ] 1. Parity check on the real setup
- [ ] 2. Switch over (binary installed, config moved, shell function removed)
- [ ] 3. Archive notice in the Python README, pushed (skipped before archiving: needs unarchive, push the notice, archive again)
- [x] 4. Python repo renamed and archived
- [x] 5. `isanager-v2` renamed to `isanager`
- [x] 6. Branch protection and Actions checked
- [x] 7. Git remote updated
- [x] 8. Local folders renamed
- [x] 9. Claude settings and CLAUDE.md cleaned *(agent)*
- [x] 10. `isanager-v2` links replaced *(agent)*
- [ ] 11. Migration docs cleaned up *(agent)*
- [ ] 12. Release workflows enabled and tested *(you, then agent)* (enabled: test with the first release PR)

Decisions to record (keep or fix):

- [x] Config and `.env` location (CWD or elsewhere) (DECISIONS.md D1)
- [x] `-h` behaviour (DECISIONS.md D2)
- [x] Invalid `LOG_LEVEL` handling (DECISIONS.md D3)
- [x] Missing or malformed `config.yaml` crash (DECISIONS.md D4)
- [x] String normalisation and case sensitivity of `code`/`group` (DECISIONS.md D5)
- [x] Pure validation (move `name` defaulting to load) (DECISIONS.md D6)
- [x] Per service error handling in `execute` instead of aborting the batch (DECISIONS.md D7)
- [x] `update` short circuit when `pull` fails (DECISIONS.md D8)
- [x] `docker image prune` once vs per service (DECISIONS.md D9)
- [x] End of run summary line (DECISIONS.md D10)
- [x] Non zero exit codes (DECISIONS.md D11)
- [x] Column width by code points vs display width (DECISIONS.md D12)
