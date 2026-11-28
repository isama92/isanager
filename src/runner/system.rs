//! The real [`Runner`]: spawns processes with `std::process`.

use std::io::{self, BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};

use super::Runner;

/// Spawns real processes. The child inherits the environment of isanager
/// (`DECISIONS.md` D20).
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemRunner;

impl Runner for SystemRunner {
    fn merged(&self, cwd: &Path, argv: &[&str], on_line: &mut dyn FnMut(&str)) -> io::Result<bool> {
        let (program, rest) = argv
            .split_first()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty command"))?;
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
}

/// Reads `reader` to the end, calling `on_line` with every line as soon as
/// its terminator arrives. `\n`, `\r\n` and a lone `\r` all end a line, like
/// Python's universal newlines in text mode (a `\r\n` also yields an empty
/// line, which callers drop anyway). Bytes that are not UTF-8 are replaced
/// with U+FFFD (`DECISIONS.md` D22).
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

    /// The child gets an empty stdin, never isanager's (`DECISIONS.md` D23),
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

    fn sh_missing(cwd: &Path) -> io::Result<bool> {
        collect(&["isanager-test-no-such-program"], cwd).0
    }
}
