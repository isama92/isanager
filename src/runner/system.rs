//! The real [`Runner`]: spawns processes with `std::process`.

use std::io::{self, BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use super::{Captured, Runner};

/// Spawns real processes. The child inherits the environment of isanager
/// (`docs/decisions.md` D20).
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemRunner;

impl Runner for SystemRunner {
    fn merged(&self, cwd: &Path, argv: &[&str], on_line: &mut dyn FnMut(&str)) -> io::Result<bool> {
        let (program, rest) = split_argv(argv)?;
        // One pipe for both streams keeps their real interleaving, like
        // Python's `stderr=STDOUT`.
        let (reader, writer) = io::pipe()?;
        let mut child = {
            let mut command = Command::new(program);
            command
                .args(rest)
                .current_dir(cwd)
                // Its output goes to the pipe, so a prompt would be invisible
                // while docker waits for an answer: give it no stdin (D23).
                .stdin(Stdio::null())
                .stdout(writer.try_clone()?)
                .stderr(writer);
            command.spawn()?
            // `command` drops here with the parent's copies of the writer,
            // otherwise the read below would never see the end of the pipe.
        };
        // On a read error the reader is dropped before waiting, so a child
        // still writing gets a broken pipe instead of blocking forever.
        let read = split_lines(BufReader::new(reader), on_line);
        let status = child.wait()?;
        read?;
        Ok(status.success())
    }

    fn attached(&self, cwd: &Path, argv: &[&str]) -> io::Result<bool> {
        let (program, rest) = split_argv(argv)?;
        let interrupted = sigint_flag()
            .map_err(|err| io::Error::new(err.kind(), format!("cannot handle Ctrl+C: {err}")))?;
        interrupted.store(false, Ordering::SeqCst);
        // stdin, stdout and stderr are inherited: docker writes straight to
        // the terminal, with its colours, and `-f` keeps following.
        let status = Command::new(program).args(rest).current_dir(cwd).status()?;
        Ok(status.success() || interrupted.load(Ordering::SeqCst))
    }

    fn captured(&self, cwd: &Path, argv: &[&str]) -> io::Result<Captured> {
        let (program, rest) = split_argv(argv)?;
        // `output` reads both pipes at once, so a child filling one of them
        // never blocks. No stdin: nothing should wait for an answer (D25).
        let output = Command::new(program)
            .args(rest)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .output()?;
        Ok(Captured {
            success: output.status.success(),
            stdout: decode(&output.stdout),
            stderr: decode(&output.stderr),
        })
    }
}

/// Decodes captured output like Python's text mode: lossily (D22, D25), with
/// `\r\n` and a lone `\r` turned into `\n` (universal newlines).
fn decode(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

fn split_argv<'a>(argv: &'a [&'a str]) -> io::Result<(&'a str, &'a [&'a str])> {
    argv.split_first()
        .map(|(program, rest)| (*program, rest))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty command"))
}

/// Set by SIGINT from the moment the first attached child is spawned.
///
/// Ctrl+C sends SIGINT to the whole foreground process group, docker
/// included. Without a handler isanager would die at once and the shell
/// prompt would come back while docker is still writing. The handler only
/// sets this flag, so isanager waits for docker to stop and then counts the
/// run as a success (`docs/decisions.md` D24). A handler, unlike ignoring the
/// signal, is reset to the default in the child on `exec`, so docker still
/// stops on Ctrl+C.
///
/// A second SIGINT while the flag is set exits isanager at once with 130,
/// the usual code for death by SIGINT. It is the way out when docker never
/// got the first one or hangs while stopping. The conditional exit is
/// registered first because signal-hook runs actions in registration order:
/// the first SIGINT finds the flag clear and only sets it.
///
/// The handler stays installed for the rest of the process. That is fine:
/// `logs` attaches once, as the last thing the run does (Part 9).
fn sigint_flag() -> io::Result<&'static Arc<AtomicBool>> {
    static FLAG: OnceLock<Arc<AtomicBool>> = OnceLock::new();
    if let Some(flag) = FLAG.get() {
        return Ok(flag);
    }
    let flag = Arc::new(AtomicBool::new(false));
    let sigint = signal_hook::consts::SIGINT;
    signal_hook::flag::register_conditional_shutdown(sigint, SIGINT_EXIT, Arc::clone(&flag))?;
    signal_hook::flag::register(sigint, Arc::clone(&flag))?;
    Ok(FLAG.get_or_init(|| flag))
}

/// Exit status after a second Ctrl+C while attached: 128 + SIGINT.
const SIGINT_EXIT: i32 = 130;

/// Reads `reader` to the end, calling `on_line` with every line as soon as
/// its terminator arrives. `\n`, `\r\n` and a lone `\r` all end a line, like
/// Python's universal newlines in text mode (a `\r\n` also yields an empty
/// line, which callers drop anyway). Bytes that are not UTF-8 are replaced
/// with U+FFFD (`docs/decisions.md` D22).
///
/// # Errors
///
/// A read error from `reader`.
pub fn split_lines(mut reader: impl BufRead, on_line: &mut dyn FnMut(&str)) -> io::Result<()> {
    let mut pending = Vec::new();
    loop {
        let buf = match reader.fill_buf() {
            Ok([]) => break,
            Ok(buf) => buf,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        let len = buf.len();
        for &byte in buf {
            if byte == b'\n' || byte == b'\r' {
                on_line(&String::from_utf8_lossy(&pending));
                pending.clear();
            } else {
                pending.push(byte);
            }
        }
        reader.consume(len);
    }
    if !pending.is_empty() {
        on_line(&String::from_utf8_lossy(&pending));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn collect(argv: &[&str], cwd: &Path) -> (io::Result<bool>, Vec<String>) {
        let mut lines = Vec::new();
        let result = SystemRunner.merged(cwd, argv, &mut |line| lines.push(line.to_owned()));
        (result, lines)
    }

    fn sh(script: &str, cwd: &Path) -> (io::Result<bool>, Vec<String>) {
        collect(&["sh", "-c", script], cwd)
    }

    #[test]
    fn split_lines_table() {
        let rows: &[(&[u8], &[&str])] = &[
            (b"", &[]),
            (b"a\n", &["a"]),
            (b"a\nb", &["a", "b"]),
            (b"a\r\nb\r\n", &["a", "", "b", ""]),
            (b"10%\r20%\rdone\n", &["10%", "20%", "done"]),
            (b"\n\n", &["", ""]),
            (b"caf\xc3\xa9 \xff\n", &["caf\u{e9} \u{fffd}"]),
        ];
        for (index, (input, expected)) in rows.iter().enumerate() {
            let mut lines = Vec::new();
            split_lines(*input, &mut |line| lines.push(line.to_owned())).unwrap();
            assert_eq!(&lines, expected, "row {}", index + 1);
        }
    }

    /// A line split across reads is joined before it is emitted.
    #[test]
    fn split_lines_across_reads() {
        let reader = io::BufReader::with_capacity(2, &b"abcdef\nxy"[..]);
        let mut lines = Vec::new();
        split_lines(reader, &mut |line| lines.push(line.to_owned())).unwrap();
        assert_eq!(lines, ["abcdef", "xy"]);
    }

    /// An interrupted read is retried, like Python since PEP 475.
    #[test]
    fn split_lines_retries_interrupted() {
        struct Flaky(bool);
        impl io::Read for Flaky {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                if self.0 {
                    return Ok(0);
                }
                self.0 = true;
                Err(io::ErrorKind::Interrupted.into())
            }
        }
        let mut calls = 0;
        split_lines(io::BufReader::new(Flaky(false)), &mut |_| calls += 1).unwrap();
        assert_eq!(calls, 0);
    }

    #[test]
    fn split_lines_read_error() {
        struct Broken;
        impl io::Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("boom"))
            }
        }
        let result = split_lines(io::BufReader::new(Broken), &mut |_| {});
        assert_eq!(result.unwrap_err().to_string(), "boom");
    }

    /// stdout and stderr share one pipe, so their order is kept.
    #[test]
    fn merges_streams_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let (result, lines) = sh("echo out; echo err >&2; echo out2", dir.path());
        assert!(result.unwrap());
        assert_eq!(lines, ["out", "err", "out2"]);
    }

    #[test]
    fn exit_status() {
        let dir = tempfile::tempdir().unwrap();
        assert!(sh("exit 0", dir.path()).0.unwrap());
        let (result, lines) = sh("echo bad >&2; exit 3", dir.path());
        assert!(!result.unwrap());
        assert_eq!(lines, ["bad"]);
    }

    /// The child gets an empty stdin, never isanager's (`docs/decisions.md` D23),
    /// so a prompt fails fast instead of waiting for an answer nobody can
    /// see. Tests may already run with stdin on `/dev/null`, so this test
    /// re-runs itself in a process whose stdin offers the answer `y`.
    #[test]
    fn stdin_is_empty() {
        const INNER: &str = "ISANAGER_TEST_STDIN_INNER";
        if std::env::var_os(INNER).is_some() {
            let dir = tempfile::tempdir().unwrap();
            let script = "if read answer; then echo \"answered $answer\"; else echo eof; fi";
            let (result, lines) = sh(script, dir.path());
            assert!(result.unwrap());
            assert_eq!(lines, ["eof"]);
            return;
        }
        let mut outer = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "runner::system::tests::stdin_is_empty"])
            .env(INNER, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Dropping the handle after writing closes the pipe. A write error
        // means the inner run already exited: its output says why.
        let _ = outer.stdin.take().unwrap().write_all(b"y\n");
        let out = outer.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{stdout}{stderr}");
        assert!(stdout.contains("1 passed"), "{stdout}{stderr}");
    }

    #[test]
    fn runs_in_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let (result, lines) = collect(&["pwd", "-P"], dir.path());
        assert!(result.unwrap());
        let real = dir.path().canonicalize().unwrap();
        assert_eq!(lines, [real.to_str().unwrap()]);
    }

    #[test]
    fn spawn_errors() {
        let dir = tempfile::tempdir().unwrap();
        let missing = sh_missing(dir.path());
        assert_eq!(missing.unwrap_err().kind(), io::ErrorKind::NotFound);
        let empty = collect(&[], dir.path()).0;
        assert_eq!(empty.unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    fn attached_sh(script: &str, cwd: &Path) -> io::Result<bool> {
        SystemRunner.attached(cwd, &["sh", "-c", script])
    }

    #[test]
    fn attached_exit_status() {
        let dir = tempfile::tempdir().unwrap();
        let rows = [("exit 0", true), ("exit 3", false), ("exit 130", false)];
        for (index, (script, want)) in rows.iter().enumerate() {
            let ok = attached_sh(script, dir.path()).unwrap();
            assert_eq!(ok, *want, "row {}", index + 1);
        }
    }

    #[test]
    fn attached_runs_in_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().canonicalize().unwrap();
        let script = format!("[ \"$(pwd -P)\" = '{}' ]", real.display());
        assert!(attached_sh(&script, dir.path()).unwrap());
    }

    #[test]
    fn attached_spawn_errors() {
        let dir = tempfile::tempdir().unwrap();
        let missing = SystemRunner.attached(dir.path(), &["isanager-test-no-such-program"]);
        assert_eq!(missing.unwrap_err().kind(), io::ErrorKind::NotFound);
        let empty = SystemRunner.attached(dir.path(), &[]);
        assert_eq!(empty.unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    /// Re-runs the test `name` alone in a child test process with `INNER`
    /// set. Signal tests need this: the SIGINT handler is process wide and
    /// a signal sent to the main test process would reach every test.
    fn rerun_alone(name: &str) -> std::process::Output {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name])
            .env(INNER, "1")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    const INNER: &str = "ISANAGER_TEST_SIGNAL_INNER";

    /// Ctrl+C sends SIGINT to the whole foreground process group. Here the
    /// child sends it to isanager and keeps running for a while, then exits
    /// 130 like an interrupted docker. isanager must survive, wait for the
    /// child, and count it as a success (`docs/decisions.md` D24).
    #[test]
    fn attached_ctrl_c_is_success() {
        if std::env::var_os(INNER).is_some() {
            let dir = tempfile::tempdir().unwrap();
            let script = "kill -INT $PPID; sleep 0.2; echo done > marker; exit 130";
            assert!(attached_sh(script, dir.path()).unwrap());
            let marker = std::fs::read_to_string(dir.path().join("marker")).unwrap();
            assert_eq!(marker, "done\n");
            // A later run without Ctrl+C is judged by its exit status again.
            assert!(!attached_sh("exit 130", dir.path()).unwrap());
            return;
        }
        let out = rerun_alone("runner::system::tests::attached_ctrl_c_is_success");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{:?} {stdout}{stderr}", out.status);
        assert!(stdout.contains("1 passed"), "{stdout}{stderr}");
    }

    /// A second Ctrl+C while the child still runs exits isanager at once
    /// with 130 (`docs/decisions.md` D24). The child drops its output first, so
    /// the pipe of the inner run closes when isanager exits, not when the
    /// orphaned child does.
    #[test]
    fn attached_second_ctrl_c_exits() {
        if std::env::var_os(INNER).is_some() {
            let dir = tempfile::tempdir().unwrap();
            let script =
                "exec >/dev/null 2>&1; kill -INT $PPID; sleep 0.2; kill -INT $PPID; sleep 2";
            let _ = attached_sh(script, dir.path());
            panic!("the second SIGINT did not exit");
        }
        let out = rerun_alone("runner::system::tests::attached_second_ctrl_c_exits");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(130), "{stdout}{stderr}");
    }

    fn captured_sh(script: &str, cwd: &Path) -> Captured {
        SystemRunner.captured(cwd, &["sh", "-c", script]).unwrap()
    }

    /// stdout and stderr come back separately, untouched, with the status.
    #[test]
    fn captured_streams_and_status() {
        let dir = tempfile::tempdir().unwrap();
        let rows = [
            ("", true, "", ""),
            (
                "printf 'a\\n b \\n'; printf 'e\\n' >&2",
                true,
                "a\n b \n",
                "e\n",
            ),
            ("echo err >&2; echo out; exit 4", false, "out\n", "err\n"),
            ("exit 1", false, "", ""),
            // Universal newlines, as in Python's text mode.
            (
                "printf 'a\\r\\nb\\rc'; printf 'x\\ry\\r\\n' >&2",
                true,
                "a\nb\nc",
                "x\ny\n",
            ),
        ];
        for (index, (script, success, stdout, stderr)) in rows.iter().enumerate() {
            let expected = Captured {
                success: *success,
                stdout: (*stdout).to_owned(),
                stderr: (*stderr).to_owned(),
            };
            assert_eq!(
                captured_sh(script, dir.path()),
                expected,
                "row {}",
                index + 1
            );
        }
    }

    /// Bytes that are not UTF-8 become U+FFFD in both streams (D22, D25).
    #[test]
    fn captured_decodes_lossily() {
        let dir = tempfile::tempdir().unwrap();
        let out = captured_sh(
            "printf 'caf\\303\\251 \\377'; printf '\\376' >&2",
            dir.path(),
        );
        assert_eq!(out.stdout, "caf\u{e9} \u{fffd}");
        assert_eq!(out.stderr, "\u{fffd}");
    }

    #[test]
    fn captured_runs_in_cwd() {
        let dir = tempfile::tempdir().unwrap();
        let out = SystemRunner.captured(dir.path(), &["pwd", "-P"]).unwrap();
        let real = dir.path().canonicalize().unwrap();
        assert_eq!(out.stdout, format!("{}\n", real.display()));
    }

    /// The child gets an empty stdin (`docs/decisions.md` D25). Like
    /// `stdin_is_empty`, it re-runs itself with stdin offering an answer.
    #[test]
    fn captured_stdin_is_empty() {
        const INNER: &str = "ISANAGER_TEST_CAPTURED_STDIN_INNER";
        if std::env::var_os(INNER).is_some() {
            let dir = tempfile::tempdir().unwrap();
            let out = captured_sh("cat; echo end", dir.path());
            assert_eq!(out.stdout, "end\n");
            return;
        }
        let mut outer = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "runner::system::tests::captured_stdin_is_empty"])
            .env(INNER, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = outer.stdin.take().unwrap().write_all(b"y\n");
        let out = outer.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{stdout}{stderr}");
        assert!(stdout.contains("1 passed"), "{stdout}{stderr}");
    }

    #[test]
    fn captured_spawn_errors() {
        let dir = tempfile::tempdir().unwrap();
        let missing = SystemRunner.captured(dir.path(), &["isanager-test-no-such-program"]);
        assert_eq!(missing.unwrap_err().kind(), io::ErrorKind::NotFound);
        let empty = SystemRunner.captured(dir.path(), &[]);
        assert_eq!(empty.unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }

    fn sh_missing(cwd: &Path) -> io::Result<bool> {
        collect(&["isanager-test-no-such-program"], cwd).0
    }
}
