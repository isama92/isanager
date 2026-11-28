//! A scripted [`Runner`] for unit tests: records every call and replays
//! queued responses, so no test spawns a process.

use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::{Captured, Runner};

/// What one call to the fake returns.
#[derive(Debug, Clone)]
pub struct Response {
    /// Raw lines handed to the line callback, in order.
    pub lines: Vec<String>,
    /// What [`Runner::captured`] returns as stdout.
    pub stdout: String,
    /// What [`Runner::captured`] returns as stderr.
    pub stderr: String,
    /// `Ok(true)` for exit status 0, `Ok(false)` for a non zero status,
    /// `Err(kind)` for a spawn failure.
    pub result: Result<bool, io::ErrorKind>,
}

impl Response {
    #[must_use]
    pub fn ok(lines: &[&str]) -> Self {
        Self::new(lines, Ok(true))
    }

    #[must_use]
    pub fn failed(lines: &[&str]) -> Self {
        Self::new(lines, Ok(false))
    }

    #[must_use]
    pub fn spawn_error(kind: io::ErrorKind) -> Self {
        Self::new(&[], Err(kind))
    }

    /// Some lines arrived, then reading the output failed.
    #[must_use]
    pub fn read_error(lines: &[&str], kind: io::ErrorKind) -> Self {
        Self::new(lines, Err(kind))
    }

    /// A finished child with separate stdout and stderr, for
    /// [`Runner::captured`].
    #[must_use]
    pub fn captured(success: bool, stdout: &str, stderr: &str) -> Self {
        Self {
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
            ..Self::new(&[], Ok(success))
        }
    }

    fn new(lines: &[&str], result: Result<bool, io::ErrorKind>) -> Self {
        let lines = lines.iter().map(|line| (*line).to_owned()).collect();
        Self {
            lines,
            stdout: String::new(),
            stderr: String::new(),
            result,
        }
    }
}

/// Records `(cwd, argv)` for every call. Responses are used in order; once
/// they run out every call succeeds with no output. A `Mutex` rather than a
/// `RefCell`, because [`Runner`] is `Sync`. One lock covers both queues,
/// so with parallel callers the n-th recorded call got the n-th response.
#[derive(Debug, Default)]
pub struct FakeRunner {
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    responses: VecDeque<Response>,
    calls: Vec<(PathBuf, Vec<String>)>,
}

impl FakeRunner {
    pub fn new(responses: impl IntoIterator<Item = Response>) -> Self {
        Self {
            state: Mutex::new(State {
                responses: responses.into_iter().collect(),
                calls: Vec::new(),
            }),
        }
    }

    /// Every `(cwd, argv)` received so far.
    ///
    /// # Panics
    ///
    /// If a test thread panicked while holding the lock.
    pub fn calls(&self) -> Vec<(PathBuf, Vec<String>)> {
        self.state.lock().unwrap().calls.clone()
    }

    /// Records the call and returns the next queued response.
    fn next(&self, cwd: &Path, argv: &[&str]) -> Response {
        let argv = argv.iter().map(|arg| (*arg).to_owned()).collect();
        let mut state = self.state.lock().unwrap();
        state.calls.push((cwd.to_owned(), argv));
        state
            .responses
            .pop_front()
            .unwrap_or_else(|| Response::ok(&[]))
    }
}

impl Runner for FakeRunner {
    fn merged(&self, cwd: &Path, argv: &[&str], on_line: &mut dyn FnMut(&str)) -> io::Result<bool> {
        let response = self.next(cwd, argv);
        for line in &response.lines {
            on_line(line);
        }
        response.result.map_err(io::Error::from)
    }

    /// Lines are ignored: an attached child writes to the terminal.
    fn attached(&self, cwd: &Path, argv: &[&str]) -> io::Result<bool> {
        self.next(cwd, argv).result.map_err(io::Error::from)
    }

    /// Lines are ignored: only stdout and stderr are returned.
    fn captured(&self, cwd: &Path, argv: &[&str]) -> io::Result<Captured> {
        let response = self.next(cwd, argv);
        let success = response.result.map_err(io::Error::from)?;
        Ok(Captured {
            success,
            stdout: response.stdout,
            stderr: response.stderr,
        })
    }
}
