//! A scripted [`Runner`] for unit tests: records every call and replays
//! queued responses, so no test spawns a process.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};

use super::Runner;

/// What one call to the fake returns.
#[derive(Debug, Clone)]
pub struct Response {
    /// Raw lines handed to the line callback, in order.
    pub lines: Vec<String>,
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

    fn new(lines: &[&str], result: Result<bool, io::ErrorKind>) -> Self {
        let lines = lines.iter().map(|line| (*line).to_owned()).collect();
        Self { lines, result }
    }
}

/// Records `(cwd, argv)` for every call. Responses are used in order; once
/// they run out every call succeeds with no output.
#[derive(Debug, Default)]
pub struct FakeRunner {
    responses: RefCell<VecDeque<Response>>,
    calls: RefCell<Vec<(PathBuf, Vec<String>)>>,
}

impl FakeRunner {
    pub fn new(responses: impl IntoIterator<Item = Response>) -> Self {
        Self {
            responses: RefCell::new(responses.into_iter().collect()),
            calls: RefCell::default(),
        }
    }

    /// Every `(cwd, argv)` received so far.
    pub fn calls(&self) -> Vec<(PathBuf, Vec<String>)> {
        self.calls.borrow().clone()
    }
}

impl FakeRunner {
    /// Records the call and returns the next queued response.
    fn next(&self, cwd: &Path, argv: &[&str]) -> Response {
        let argv = argv.iter().map(|arg| (*arg).to_owned()).collect();
        self.calls.borrow_mut().push((cwd.to_owned(), argv));
        self.responses
            .borrow_mut()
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
}
