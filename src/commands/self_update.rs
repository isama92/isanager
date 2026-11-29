//! `self-update`: replaces the running binary with the latest GitHub release
//! (`docs/decisions.md` D31).
//!
//! Like the docker commands, it shells out: `curl` asks GitHub for the latest
//! release and downloads its tarball and checksum, `sha256sum` checks it and
//! `tar` unpacks it. Every call goes through [`Runner::captured`], so the
//! steps are tested with the fake runner. Only the final copy over the
//! running binary touches the file system directly.

use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::runner::{self, Runner};

/// The repository URL from `Cargo.toml`, e.g. `https://github.com/owner/repo`.
pub const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// The version of the running binary.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The only architecture with a release binary (see `release.yml`).
const RELEASE_ARCH: &str = "x86_64";

/// A release version, `major.minor.patch`, compared numerically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
}

impl Version {
    /// Parses `X.Y.Z` or a tag `vX.Y.Z`. Anything else is `None`.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let mut parts = text.split('.').map(|part| {
            (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
                .then(|| part.parse().ok())
                .flatten()
        });
        let version = Self {
            major: parts.next()??,
            minor: parts.next()??,
            patch: parts.next()??,
        };
        parts.next().is_none().then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// `owner/repo` from `https://github.com/owner/repo` (a trailing `/` or
/// `.git` is allowed). `None` for anything else.
#[must_use]
pub fn repo_from_url(url: &str) -> Option<&str> {
    let repo = url
        .strip_prefix("https://github.com/")?
        .trim_end_matches('/');
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    let (owner, name) = repo.split_once('/')?;
    (!owner.is_empty() && !name.is_empty() && !name.contains('/')).then_some(repo)
}

/// The version in GitHub's answer for the latest release (`tag_name`).
///
/// # Errors
///
/// A short reason when the answer is not JSON, has no `tag_name` or the tag
/// is not a version.
pub fn latest_version(json: &str) -> Result<Version, String> {
    let value: serde_json::Value = serde_json::from_str(json)
        .map_err(|err| format!("unexpected answer from GitHub: {err}"))?;
    let tag = value
        .get("tag_name")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| "unexpected answer from GitHub: no tag_name".to_owned())?;
    Version::parse(tag).ok_or_else(|| format!("unexpected release tag '{tag}'"))
}

/// The release tarball for `version` on `arch`, or `None` when no release
/// binary exists for it.
#[must_use]
pub fn asset_name(version: Version, arch: &str) -> Option<String> {
    (arch == RELEASE_ARCH).then(|| format!("isanager-v{version}-{arch}-unknown-linux-gnu.tar.gz"))
}

/// Why `self-update` stopped. Every case exits 1 (D11).
#[derive(Debug, Error)]
pub enum SelfUpdateError {
    /// A step failed: `step` says which, `reason` why (the first line of the
    /// tool's stderr, or the OS error).
    #[error("self-update failed: {step}: {reason}")]
    Step { step: String, reason: String },
    #[error("no release binary for {0}, build from source")]
    UnsupportedArch(String),
    #[error("cannot replace {}: {source}, run: sudo isanager self-update", path.display())]
    Replace { path: PathBuf, source: io::Error },
}

/// What `self-update` did. Displays the line printed on success.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    UpToDate(Version),
    Updated { from: Version, to: Version },
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UpToDate(version) => write!(f, "isanager {version} is up to date"),
            Self::Updated { from, to } => write!(f, "isanager updated from {from} to {to}"),
        }
    }
}

/// Where and what `self-update` works on, injected so the steps are tested
/// without the network or the real binary.
pub struct Plan<'a> {
    /// The running version.
    pub current: Version,
    /// `owner/repo` on GitHub.
    pub repo: &'a str,
    /// `std::env::consts::ARCH`.
    pub arch: &'a str,
    /// An empty folder for the downloads.
    pub work_dir: &'a Path,
    /// The binary to replace.
    pub target: &'a Path,
}

/// Runs `argv` in the work dir and returns its stdout, or the step error.
fn step(
    runner: &dyn Runner,
    dir: &Path,
    name: &str,
    argv: &[&str],
) -> Result<String, SelfUpdateError> {
    let fail = |reason: String| SelfUpdateError::Step {
        step: name.to_owned(),
        reason,
    };
    let output = runner
        .captured(dir, argv)
        .map_err(|err| fail(runner::cannot_run(argv, &err)))?;
    if output.success {
        return Ok(output.stdout);
    }
    let first = output
        .stderr
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("it failed without a message");
    Err(fail(first.to_owned()))
}

/// The steps of `self-update`, with the runner and the installer injected:
/// ask for the latest release, stop when it is not newer, download the
/// tarball and its checksum, check it, unpack it, and install the binary.
///
/// # Errors
///
/// See [`SelfUpdateError`].
pub fn run_with(
    runner: &dyn Runner,
    plan: &Plan<'_>,
    install: &dyn Fn(&Path, &Path) -> io::Result<()>,
) -> Result<Outcome, SelfUpdateError> {
    let dir = plan.work_dir;
    let api = format!("https://api.github.com/repos/{}/releases/latest", plan.repo);
    let answer = step(
        runner,
        dir,
        "checking the latest release",
        &["curl", "-fsSL", &api],
    )?;
    let latest = latest_version(&answer).map_err(|reason| SelfUpdateError::Step {
        step: "checking the latest release".to_owned(),
        reason,
    })?;
    if latest <= plan.current {
        return Ok(Outcome::UpToDate(plan.current));
    }
    let asset = asset_name(latest, plan.arch)
        .ok_or_else(|| SelfUpdateError::UnsupportedArch(plan.arch.to_owned()))?;
    let checksum = format!("{asset}.sha256");
    let base = format!(
        "https://github.com/{}/releases/download/v{latest}",
        plan.repo
    );
    for file in [&asset, &checksum] {
        let url = format!("{base}/{file}");
        step(
            runner,
            dir,
            &format!("downloading {file}"),
            &["curl", "-fsSL", "-o", file, &url],
        )?;
    }
    step(
        runner,
        dir,
        "checking the checksum",
        &["sha256sum", "-c", &checksum],
    )?;
    step(
        runner,
        dir,
        "unpacking",
        &["tar", "-xzf", &asset, "isanager"],
    )?;
    install(&dir.join("isanager"), plan.target).map_err(|source| SelfUpdateError::Replace {
        path: plan.target.to_owned(),
        source,
    })?;
    Ok(Outcome::Updated {
        from: plan.current,
        to: latest,
    })
}

/// Replaces `target` with `new`: copies it next to `target` as
/// `.<name>.new`, makes it executable, flushes it to disk and renames it
/// over `target`, so the binary is never half written. The staged copy is removed on failure.
///
/// # Errors
///
/// The I/O error of the step that failed, e.g. no permission on the folder.
pub fn install(new: &Path, target: &Path) -> io::Result<()> {
    let staged = target.with_file_name(format!(
        ".{}.new",
        target
            .file_name()
            .map_or_else(Default::default, |name| name.to_string_lossy())
    ));
    let result = fs::copy(new, &staged)
        .and_then(|_| fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)))
        // On disk before the rename, so a crash never leaves an empty binary.
        .and_then(|()| fs::File::open(&staged)?.sync_all())
        .and_then(|()| fs::rename(&staged, target));
    if result.is_err() {
        let _ = fs::remove_file(&staged);
    }
    result
}

/// Runs `self-update` for the running binary with the real runner,
/// installer and a fresh private temp dir, which is removed afterwards.
///
/// # Errors
///
/// See [`SelfUpdateError`].
pub fn run(runner: &dyn Runner) -> Result<Outcome, SelfUpdateError> {
    let prepare = |reason: io::Error| SelfUpdateError::Step {
        step: "preparing".to_owned(),
        reason: reason.to_string(),
    };
    let current = Version::parse(VERSION).ok_or_else(|| SelfUpdateError::Step {
        step: "preparing".to_owned(),
        reason: format!("unexpected own version '{VERSION}'"),
    })?;
    let repo = repo_from_url(REPOSITORY).ok_or_else(|| SelfUpdateError::Step {
        step: "preparing".to_owned(),
        reason: format!("unexpected repository '{REPOSITORY}'"),
    })?;
    let target = std::env::current_exe().map_err(prepare)?;
    // A fresh private dir: random name, mode 0700, never an existing path.
    // A predictable or reused dir in a shared /tmp would let another local
    // user swap the binary between the checksum check and the install.
    let work_dir = tempfile::Builder::new()
        .prefix("isanager-self-update-")
        .tempdir()
        .map_err(prepare)?;
    let plan = Plan {
        current,
        repo,
        arch: std::env::consts::ARCH,
        work_dir: work_dir.path(),
        target: &target,
    };
    let outcome = run_with(runner, &plan, &install);
    let _ = work_dir.close();
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::fake::{FakeRunner, Response};
    use std::cell::RefCell;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn parses_versions() {
        let rows = [
            ("0.1.4", Some((0, 1, 4))),
            ("v1.20.300", Some((1, 20, 300))),
            ("v0.0.0", Some((0, 0, 0))),
            ("1.2", None),
            ("1.2.3.4", None),
            ("1.2.x", None),
            ("1..3", None),
            ("v", None),
            ("", None),
            ("1.2.+3", None),
            ("V1.2.3", None),
            ("99999999999999999999.0.0", None),
        ];
        for (text, expected) in rows {
            let expected = expected.map(|(major, minor, patch)| Version {
                major,
                minor,
                patch,
            });
            assert_eq!(Version::parse(text), expected, "{text:?}");
        }
    }

    #[test]
    fn compares_versions_numerically() {
        assert!(v("0.1.10") > v("0.1.4"));
        assert!(v("0.2.0") > v("0.1.99"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert_eq!(v("v0.1.4"), v("0.1.4"));
        assert_eq!(v("0.1.4").to_string(), "0.1.4");
    }

    #[test]
    fn repo_urls() {
        let rows = [
            (
                "https://github.com/isama92/isanager",
                Some("isama92/isanager"),
            ),
            ("https://github.com/a/b/", Some("a/b")),
            ("https://github.com/a/b.git", Some("a/b")),
            ("https://github.com/a", None),
            ("https://github.com/a/b/c", None),
            ("https://github.com//b", None),
            ("https://gitlab.com/a/b", None),
            ("", None),
        ];
        for (url, expected) in rows {
            assert_eq!(repo_from_url(url), expected, "{url:?}");
        }
        assert_eq!(repo_from_url(REPOSITORY), Some("isama92/isanager"));
        assert!(Version::parse(VERSION).is_some());
    }

    #[test]
    fn latest_versions() {
        let rows = [
            (r#"{"tag_name":"v0.2.0","name":"x"}"#, Ok("0.2.0")),
            (r#"{"tag_name":"0.2.0"}"#, Ok("0.2.0")),
            (
                r#"{"message":"API rate limit exceeded"}"#,
                Err("unexpected answer from GitHub: no tag_name"),
            ),
            (
                r#"{"tag_name":7}"#,
                Err("unexpected answer from GitHub: no tag_name"),
            ),
            (
                r#"{"tag_name":"nightly"}"#,
                Err("unexpected release tag 'nightly'"),
            ),
        ];
        for (json, expected) in rows {
            let got = latest_version(json).map(|version| version.to_string());
            assert_eq!(
                got,
                expected.map(str::to_owned).map_err(str::to_owned),
                "{json}"
            );
        }
        let err = latest_version("<html>").unwrap_err();
        assert!(err.starts_with("unexpected answer from GitHub: "), "{err}");
    }

    #[test]
    fn asset_names() {
        assert_eq!(
            asset_name(v("0.1.4"), "x86_64").as_deref(),
            Some("isanager-v0.1.4-x86_64-unknown-linux-gnu.tar.gz")
        );
        assert_eq!(asset_name(v("0.1.4"), "aarch64"), None);
    }

    #[test]
    fn outcome_messages() {
        assert_eq!(
            Outcome::UpToDate(v("0.1.4")).to_string(),
            "isanager 0.1.4 is up to date"
        );
        assert_eq!(
            Outcome::Updated {
                from: v("0.1.2"),
                to: v("0.1.4")
            }
            .to_string(),
            "isanager updated from 0.1.2 to 0.1.4"
        );
    }

    const ASSET: &str = "isanager-v0.2.0-x86_64-unknown-linux-gnu.tar.gz";
    const LATEST: &str = r#"{"tag_name":"v0.2.0"}"#;

    /// The result, the argvs run and the installer calls of [`run_plan`].
    type PlanRun = (
        Result<Outcome, String>,
        Vec<String>,
        Vec<(PathBuf, PathBuf)>,
    );

    /// Runs `run_with` from version `current` on `arch` with `responses`.
    /// Returns the result, the argvs run and the installer calls.
    fn run_plan(
        current: &str,
        arch: &str,
        responses: Vec<Response>,
        install_result: fn() -> io::Result<()>,
    ) -> PlanRun {
        let runner = FakeRunner::new(responses);
        let installed = RefCell::new(Vec::new());
        let plan = Plan {
            current: v(current),
            repo: "o/r",
            arch,
            work_dir: Path::new("/work"),
            target: Path::new("/bin/isanager"),
        };
        let result = run_with(&runner, &plan, &|new, target| {
            installed
                .borrow_mut()
                .push((new.to_owned(), target.to_owned()));
            install_result()
        });
        let argvs = runner
            .calls()
            .into_iter()
            .map(|(cwd, argv)| {
                assert_eq!(cwd, Path::new("/work"));
                argv.join(" ")
            })
            .collect();
        (
            result.map_err(|err| err.to_string()),
            argvs,
            installed.into_inner(),
        )
    }

    fn ok(stdout: &str) -> Response {
        Response::captured(true, stdout, "")
    }

    #[test]
    fn updates_to_a_newer_release() {
        let (result, argvs, installed) = run_plan(
            "0.1.4",
            "x86_64",
            vec![ok(LATEST), ok(""), ok(""), ok("OK"), ok("")],
            || Ok(()),
        );
        assert_eq!(
            result,
            Ok(Outcome::Updated {
                from: v("0.1.4"),
                to: v("0.2.0")
            })
        );
        let base = "https://github.com/o/r/releases/download/v0.2.0";
        assert_eq!(
            argvs,
            vec![
                "curl -fsSL https://api.github.com/repos/o/r/releases/latest".to_owned(),
                format!("curl -fsSL -o {ASSET} {base}/{ASSET}"),
                format!("curl -fsSL -o {ASSET}.sha256 {base}/{ASSET}.sha256"),
                format!("sha256sum -c {ASSET}.sha256"),
                format!("tar -xzf {ASSET} isanager"),
            ]
        );
        assert_eq!(
            installed,
            vec![(
                PathBuf::from("/work/isanager"),
                PathBuf::from("/bin/isanager")
            )]
        );
    }

    #[test]
    fn stops_when_up_to_date() {
        for current in ["0.2.0", "0.3.0"] {
            let (result, argvs, installed) =
                run_plan(current, "x86_64", vec![ok(LATEST)], || Ok(()));
            assert_eq!(result, Ok(Outcome::UpToDate(v(current))), "{current}");
            assert_eq!(argvs.len(), 1, "{current}");
            assert!(installed.is_empty(), "{current}");
        }
    }

    #[test]
    fn unsupported_arch() {
        let (result, argvs, _) = run_plan("0.1.0", "aarch64", vec![ok(LATEST)], || Ok(()));
        assert_eq!(
            result,
            Err("no release binary for aarch64, build from source".to_owned())
        );
        assert_eq!(argvs.len(), 1);
    }

    /// Each failing step stops the run with its name and the first stderr
    /// line, and nothing is installed.
    #[test]
    fn failing_steps() {
        let failed = |stderr: &str| Response::captured(false, "", stderr);
        let rows: Vec<(Vec<Response>, &str)> = vec![
            (
                vec![failed("\n  curl: (6) Could not resolve host\nmore\n")],
                "self-update failed: checking the latest release: curl: (6) Could not resolve host",
            ),
            (
                vec![ok("not json")],
                "self-update failed: checking the latest release: unexpected answer from GitHub: expected ident at line 1 column 2",
            ),
            (
                vec![ok(LATEST), failed("curl: (22) 404")],
                "self-update failed: downloading isanager-v0.2.0-x86_64-unknown-linux-gnu.tar.gz: curl: (22) 404",
            ),
            (
                vec![ok(LATEST), ok(""), failed("")],
                "self-update failed: downloading isanager-v0.2.0-x86_64-unknown-linux-gnu.tar.gz.sha256: it failed without a message",
            ),
            (
                vec![
                    ok(LATEST),
                    ok(""),
                    ok(""),
                    failed("sha256sum: WARNING: 1 computed checksum did NOT match"),
                ],
                "self-update failed: checking the checksum: sha256sum: WARNING: 1 computed checksum did NOT match",
            ),
            (
                vec![
                    ok(LATEST),
                    ok(""),
                    ok(""),
                    ok(""),
                    failed("tar: isanager: Not found in archive"),
                ],
                "self-update failed: unpacking: tar: isanager: Not found in archive",
            ),
        ];
        for (index, (responses, message)) in rows.into_iter().enumerate() {
            let (result, _, installed) = run_plan("0.1.0", "x86_64", responses, || Ok(()));
            assert_eq!(result, Err(message.to_owned()), "row {}", index + 1);
            assert!(installed.is_empty(), "row {}", index + 1);
        }
    }

    #[test]
    fn missing_tool() {
        let (result, _, _) = run_plan(
            "0.1.0",
            "x86_64",
            vec![Response::spawn_error(io::ErrorKind::NotFound)],
            || Ok(()),
        );
        let reason = io::Error::from(io::ErrorKind::NotFound);
        assert_eq!(
            result,
            Err(format!(
                "self-update failed: checking the latest release: cannot run curl: {reason}"
            ))
        );
    }

    #[test]
    fn replace_error_suggests_sudo() {
        let (result, _, _) = run_plan(
            "0.1.0",
            "x86_64",
            vec![ok(LATEST), ok(""), ok(""), ok(""), ok("")],
            || Err(io::ErrorKind::PermissionDenied.into()),
        );
        let reason = io::Error::from(io::ErrorKind::PermissionDenied);
        assert_eq!(
            result,
            Err(format!(
                "cannot replace /bin/isanager: {reason}, run: sudo isanager self-update"
            ))
        );
    }

    #[test]
    fn installs_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let new = dir.path().join("new");
        let target = dir.path().join("isanager");
        fs::write(&new, "new").unwrap();
        fs::write(&target, "old").unwrap();
        install(&new, &target).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "new");
        let mode = fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert!(!dir.path().join(".isanager.new").exists());
    }

    #[test]
    fn install_failure_leaves_no_staged_copy() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("isanager");
        fs::write(&target, "old").unwrap();
        // The new binary does not exist: the copy fails.
        let err = install(&dir.path().join("missing"), &target).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read_to_string(&target).unwrap(), "old");
        assert!(!dir.path().join(".isanager.new").exists());
        // The target is a directory: the rename fails after the copy.
        let target_dir = dir.path().join("dir");
        fs::create_dir(&target_dir).unwrap();
        fs::create_dir(target_dir.join("x")).unwrap();
        let new = dir.path().join("new");
        fs::write(&new, "new").unwrap();
        assert!(install(&new, &target_dir).is_err());
        assert!(!dir.path().join(".dir.new").exists());
    }
}
