# CLAUDE.md

Guidance for Claude Code when working in this repository.

## Project

`isanager` is a Linux CLI that wraps `docker compose` to manage services declared in `config.yaml`: `up`, `down`, `update`, `recreate`, `logs` and `status`, on one service, several services, groups (`-g`) or all services (`-a`).

isanager is a Rust rewrite of the original Python implementation, now archived at https://github.com/isama92/isanager-python. `docs/decisions.md` records every place where Rust deliberately differs from Python. "Part N" in comments, tests and `docs/decisions.md` refers to the migration inventory `RUST_MIGRATION.md`, deleted after the migration: read it with `git show f580aee:RUST_MIGRATION.md`.

The project, crate, binary and repository are all called `isanager`.

## Commands

```bash
cargo build                         # build
cargo run -- status                 # run the CLI
cargo test                          # all tests
cargo test validate                 # tests whose name contains "validate"
cargo test --test cli               # only the end to end tests
cargo cov                           # tests with coverage, fails below 98% lines
cargo llvm-cov --html --open        # browsable coverage report
```

The toolchain is pinned in `rust-toolchain.toml` (rustup installs it automatically). Its major.minor must equal `rust-version` in `Cargo.toml`. CI checks this, and Dependabot toolchain PRs need `rust-version` bumped by hand. `cargo cov` is an alias in `.cargo/config.toml`. A hook runs `cargo fmt` after every edit.

## Quality gate

Run all five before claiming anything is done. CI runs exactly the same commands (`.github/workflows/ci.yml`) on the same pinned toolchain. CI pins `cargo-llvm-cov` 0.9.2 and `cargo-deny` 0.22.2: install the same versions locally (`cargo install --locked cargo-llvm-cov@0.9.2 cargo-deny@0.22.2`) and bump both places together. CI can still go red without a code change when a new RustSec advisory is published, so always confirm CI on the PR.

```bash
cargo fmt --all --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-features
cargo cov
cargo deny check
```

If you change one of these commands, change it in CI in the same commit.

CI job names (`Format`, `Clippy`, `Test`, `Coverage (98% lines)`, `Dependencies (cargo-deny)`) are required status checks in the repository rulesets, matched by name. Never rename or remove a job without telling the owner first, so the rulesets can be updated in the same step; otherwise every PR stays blocked.

Coverage is measured with `cargo-llvm-cov`, threshold 98% lines (raised from 95% after the migration, with room for a few untested defensive branches). The threshold is also in the CI job name: change both, and the required check in the `main: protect` ruleset, in the same step. Excluded: `tests/` only (test code, helpers and fixtures), which cargo-llvm-cov leaves out by default. Coverage from the `isanager` binary spawned by the end to end tests counts, so `main.rs` and process spawning are not excluded. `#[coverage(off)]` is unstable, so a new exclusion means a separate file plus an `--ignore-filename-regex` anchored to the workspace in `.cargo/config.toml`, and it needs a `docs/decisions.md` entry and the owner's approval first.

## Architecture

One package: a library with all logic and a thin binary. `src/main.rs` only forwards the process arguments to `isanager::run` (which forwards to `app::run`) and returns its `ExitCode`. Modules:

| Module | Part | Role |
|---|---|---|
| `cli.rs` | 1 | clap derive, lowercasing |
| `settings.rs`, `logging.rs` | 0, 2 | config dir (D1), `isanager.ini` log level (D20), `base_dir` (D15) and `config_file` (D29), stderr logger |
| `config.rs` | 3 | YAML loading, typed `Service` model, `priority` (D30), `disabled` services (D32), `build` (D35) |
| `validate.rs` | 4 | ordered rules as a `ValidationError` enum |
| `targets.rs` | 5 | target resolution |
| `expand.rs` | 6 | `${VAR}` and `$VAR` expansion (D28) with an injected env lookup |
| `runner/mod.rs`, `runner/system.rs`, `runner/fake.rs` | 7 | `Runner` trait (the docker seam), service path resolution (`resolve_cwd`, D15), the real implementation and the test `FakeRunner` |
| `commands/mod.rs`, `commands/compose.rs`, `commands/logs.rs` | 8, 9 | `up`, `down`, `update`, `recreate`, `logs` |
| `commands/suspend.rs` | D34 | `suspend` and `resume`: running services saved to the state dir (`settings::state_dir`), `down`/`up` in priority order through `compose::run_outcome` |
| `commands/check_disabled.rs` | D33 | `check-disabled`: the `status` collection and table for `disabled: true` services, and the running summary |
| `commands/self_update.rs` | D31 | `self-update`: latest release through `curl`, `sha256sum` and `tar` (via `Runner::captured`), atomic replace of the running binary |
| `commands/status/` (`collect.rs`, `ps.rs`, `summary.rs`, `table.rs`) | 10a to 10d | `status`: parallel collection, ps JSON parsing, summary rules, table rendering |
| `app.rs` | 11 | dispatch and exit codes (D11) |

### Testing docker without docker

- **Unit tests:** the `Runner` trait has one method per spawn mode: merged streamed output (7a), attached terminal (7b), captured stdout and stderr (10a). The trait is `Sync` because `status` shares one runner between its threads. A `FakeRunner` records `(cwd, argv)` and returns scripted results in call order, so tests where several parallel services reach it give them all the same response. Logic around spawning (trimming, debug vs error logging, update sequencing, status error rows) lives above the trait in pure functions.
- **End to end tests** (`tests/cli.rs`): always spawn the binary through the `isanager()` helper, never with `Command::new` directly. The helper gives every invocation a fresh temp dir as `ISANAGER_CONFIG_DIR`, a separate empty working directory, an empty temp `HOME`, `tests/fixtures/bin` first on `PATH` (without empty entries), an empty temp `TMPDIR`, and removes `NO_COLOR`, `XDG_CONFIG_HOME`, `XDG_STATE_HOME` (the `suspend` list then lives under the temp `HOME`) and the `FAKE_DOCKER_*` and `FAKE_CURL_*` variables from the inherited env (set them explicitly when a test needs them). `isanager_copy()` is the same but runs a copy of the binary at `binary_copy()`, for `self-update` tests: never let a test replace the real test binary. `write_service_config()` writes a `config.yaml` whose service dir exists, for tests where docker must really run. `run_on_pty()` puts the child's stdout on a pseudo terminal (dev-dependency `rustix`, features `fs` and `pty`) for tests that depend on stdout being a terminal, such as colours. If the end to end tests ever move into several files, move the helpers to `tests/common/mod.rs` rather than copying them.
- **Fake docker:** the POSIX shell script `tests/fixtures/bin/docker` shadows the real one on `PATH`. If `FAKE_DOCKER_LOG` is set it appends `<physical cwd>: <argv>` per call, it prints `FAKE_DOCKER_STDOUT` and `FAKE_DOCKER_STDERR` when non empty, and exits with `FAKE_DOCKER_EXIT` (default 0). `tests/fake_docker.rs` pins this contract: extend both together.
- **Fake curl:** `tests/fixtures/bin/curl` serves files from `FAKE_CURL_DIR` by the last part of the URL (stdout, or `-o FILE`), exits 22 for a missing file, and appends its arguments to `FAKE_CURL_LOG` when set. `tests/fake_curl.rs` pins this contract. The `self-update` tests build a real tarball and `.sha256` with `tar` and `sha256sum`.
- **Real processes in unit tests:** `runner/system.rs` tests spawn `sh` and `pwd`, never `docker`. A test that needs its own stdin or sends a signal re-runs itself alone in a child test process (`stdin_is_empty`, `rerun_alone`), so neither reaches the other tests. Any `attached` call installs the process wide SIGINT handler, so once one has run, Ctrl+C no longer stops the test binary at once (a second Ctrl+C still does).
- Never run the real `docker` (it is denied in `.claude/settings.json`).

## Packaging and release

- `config.yaml.example` and `isanager.ini.example` are the user facing examples. The end to end test `examples_load_and_run` loads both, so keep them valid when a format changes, and keep every example `path` absolute or `${VAR}` based (D15).
- Versioning is automated by release-plz (`.github/workflows/release-plz.yml`, `.github/release-plz.toml`) from Conventional Commit messages. Never bump `version` in `Cargo.toml` by hand: on every push to `main` while a `feat:` or `fix:` commit is pending since the last release (`release_commits` in `.github/release-plz.toml`), release-plz opens or updates a `chore: release X.Y.Z` PR that bumps `Cargo.toml`, `Cargo.lock` and `CHANGELOG.md`. Other types (`chore:`, `docs:`, ...) never open one on their own: they wait in the changelog for the next feature or fix release. Merging the release PR tags `vX.Y.Z` and publishes the GitHub release, which triggers `release.yml` to build and attach the Linux x86_64 tarball and its `.sha256`. release-plz uses the `RELEASE_PLZ_TOKEN` secret (a fine-grained PAT), so the release it creates triggers `release.yml`, which uploads with the built in `GITHUB_TOKEN`.
- Never add `publish = false` to `Cargo.toml`: release-plz would stop tagging. crates.io publishing is off in `.github/release-plz.toml`. Because the crate is not private, `deny.toml` allows its own `GPL-3.0-or-later` through a crate scoped exception.
- The release workflows do not run on pull requests, so they add no status checks.

## Conventions

- Errors are typed enums with `thiserror`, one per domain. No `anyhow`. `ValidationError` variants keep the messages of the Python version.
- Library code never panics: clippy denies `unwrap`, `expect`, `panic!`, `todo!`, `unimplemented!`, `unreachable!` and slice indexing outside tests (use `get` and return an error). `unsafe` is denied.
- User facing messages stay stable: changing one is a behaviour change (see the end of the workflow).
- Never mutate the process environment in tests (`std::env::set_var` is `unsafe` in Rust 2024). Pass an env lookup into the code under test, or set env on the spawned `Command`.
- Prefer table driven tests, one row per case.
- Every new dependency must pass `cargo deny check`. Prefer the standard library when it is enough.
- Commit `Cargo.lock`.
- GitHub Actions are pinned to a commit SHA with a `# vX.Y.Z` comment (Dependabot keeps both up to date). Resolve SHAs with `gh api`, never guess them.
- Docs and comments in UK English.

## Workflow for every change

1. Create a branch from an up to date `main`, one change per branch:
   `feat/short-name`, `fix/short-name`, `chore/short-name` or `docs/short-name`.
   The PR title is the squash commit message, so it must be a Conventional Commit (`feat: ...`, `fix: ...`, `chore: ...`, `docs: ...`; `feat!:` or a `BREAKING CHANGE:` footer for breaking changes): release-plz picks the next version from it.
2. Write the tests first, see them fail, then implement.
3. Run the full quality gate. Only when it passes is the change done.
4. Commit, push and open a PR assigned to the owner (`gh pr create --assignee @me`).
5. Run `/code-review high <PR number> --comment`.
6. Fix the findings you agree with, reply on the PR to the ones you do not agree with giving the reason, and resolve the threads you addressed. The rulesets require every conversation to be resolved before merging. Push again.
7. Check that CI is green on the PR (`gh pr checks <PR number>`).
8. When CI is green and every conversation is resolved, merge the PR with the admin bypass and clean up:
   ```bash
   gh pr merge <PR number> --admin --squash --delete-branch --subject "<PR title> (#<PR number>)"
   gh pr view <PR number> --json state --jq .state   # must print MERGED before going on
   git switch main && git pull --ff-only
   git branch -D <branch>                            # only if it still exists locally
   git remote prune origin
   ```
   If the merge is refused (CI red, unresolved conversation, conflict), do not force it: fix the cause or report it in the summary. Never push to `main` directly.

A change that makes behaviour differ from the Python version, or changes a documented behaviour, goes into `docs/decisions.md` in the same PR, after the owner confirms it.
