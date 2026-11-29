//! Contract of the fake `curl` in `tests/fixtures/bin`, which the
//! `self-update` end to end tests rely on. The script is spawned directly
//! here: these tests check the fixture, not the isanager binary.

use std::path::Path;
use std::process::{Command, Output};

use tempfile::TempDir;

/// The fake curl run in `cwd` with `FAKE_CURL_DIR` set to `serve` and
/// `FAKE_CURL_LOG` to `log`.
fn fake_curl(cwd: &Path, serve: &Path, log: &Path, args: &[&str]) -> Output {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/bin/curl");
    Command::new(script)
        .args(args)
        .current_dir(cwd)
        .env("FAKE_CURL_DIR", serve)
        .env("FAKE_CURL_LOG", log)
        .output()
        .expect("failed to run the fake curl")
}

fn temp() -> TempDir {
    tempfile::tempdir().expect("failed to create a temp dir")
}

#[test]
fn serves_by_url_basename_to_stdout() {
    let (cwd, serve) = (temp(), temp());
    let log = cwd.path().join("log");
    std::fs::write(serve.path().join("latest"), "{\"tag_name\":\"v1.0.0\"}").unwrap();
    let out = fake_curl(
        cwd.path(),
        serve.path(),
        &log,
        &["-fsSL", "https://api.github.com/repos/o/r/releases/latest"],
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout, b"{\"tag_name\":\"v1.0.0\"}");
    assert_eq!(
        std::fs::read_to_string(&log).unwrap(),
        "-fsSL https://api.github.com/repos/o/r/releases/latest\n"
    );
}

#[test]
fn writes_to_the_output_file() {
    let (cwd, serve) = (temp(), temp());
    std::fs::write(serve.path().join("a.tar.gz"), "data").unwrap();
    let out = fake_curl(
        cwd.path(),
        serve.path(),
        &cwd.path().join("log"),
        &["-fsSL", "-o", "a.tar.gz", "https://x/download/v1/a.tar.gz"],
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout, b"");
    assert_eq!(
        std::fs::read_to_string(cwd.path().join("a.tar.gz")).unwrap(),
        "data"
    );
}

#[test]
fn missing_file_exits_22() {
    let (cwd, serve) = (temp(), temp());
    let out = fake_curl(
        cwd.path(),
        serve.path(),
        &cwd.path().join("log"),
        &["-fsSL", "https://x/nope"],
    );
    assert_eq!(out.status.code(), Some(22));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "curl: (22) The requested URL returned error: 404\n"
    );
}
