//! Extract runner diagnostics from a local text log in one pass.
use crate::{files, index::project::private};
use std::{collections::BTreeSet, io};

fn clean(bytes: &mut [u8]) -> std::borrow::Cow<'_, str> {
    let Some(mut i) = bytes.iter().position(|&b| b < 32) else {
        return String::from_utf8_lossy(bytes);
    };
    // Compact in the reader's buffer. Only invalid UTF-8 needs an owned line.
    let mut kept = i;
    while i < bytes.len() {
        let c = bytes[i];
        i += 1;
        if c == 27 && bytes.get(i) == Some(&b'[') {
            i += 1;
            while i < bytes.len() {
                i += 1;
                if (64..=126).contains(&bytes[i - 1]) {
                    break;
                }
            }
        } else if c >= 32 || c == 9 {
            bytes[kept] = c;
            kept += 1;
        }
    }
    String::from_utf8_lossy(&bytes[..kept])
}
fn starts_number(s: &str) -> bool {
    matches!(s.as_bytes().first(), Some(b'0'..=b'9' | b'+'))
}
fn counted(s: &str, suffix: &str) -> bool {
    starts_number(s)
        && s.split_once(' ')
            .is_some_and(|(n, rest)| n.parse::<usize>().is_ok() && rest.starts_with(suffix))
}
fn python_case(s: &str) -> bool {
    (s.starts_with("FAILED ") || s.starts_with("ERROR ")) && (s.contains("::") || s.contains(".py"))
}
fn playwright_case(s: &str) -> bool {
    starts_number(s)
        && s.split_once(") ").is_some_and(|(n, case)| {
            n.parse::<u32>().is_ok()
                && (case.starts_with('[')
                    || case.contains(" › ")
                    || case.contains(".spec.")
                    || case.contains(".test."))
        })
}
/// What a shell says about a dead program, without its signal number.
const DEATHS: [&str; 11] = [
    "killed",
    "terminated",
    "aborted",
    "abort trap",
    "abort",
    "segmentation fault",
    "bus error",
    "illegal instruction",
    "illegal hardware instruction",
    "trace/bpt trap",
    "trace trap",
];
/// `x.sh: line 1: 123 Killed: 9  cmd`, `zsh: killed  cmd` or a bare `Killed: 9`.
fn died(line: &str) -> bool {
    // The text after the word, which must end there.
    let death = |s: &str| {
        let first = s.as_bytes().first()?.to_ascii_lowercase();
        if !DEATHS.iter().any(|w| w.as_bytes()[0] == first) {
            return None;
        }
        DEATHS
            .iter()
            .filter_map(|w| {
                let (word, rest) = s.split_at_checked(w.len())?;
                word.eq_ignore_ascii_case(w).then_some(rest)
            })
            .find(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric()))
            .map(str::to_ascii_lowercase)
    };
    if let Some(rest) = line.strip_prefix("zsh: ") {
        return death(rest).is_some();
    }
    let number = |s: &str| s.parse::<u32>().is_ok();
    // Reject ordinary output before constructing a substring searcher.
    if line.contains(": line ")
        && let Some((_, rest)) = line.split_once(": line ")
    {
        return rest.split_once(": ").is_some_and(|(at, rest)| {
            rest.trim_start().split_once(' ').is_some_and(|(pid, end)| {
                number(at) && number(pid) && death(end.trim_start()).is_some()
            })
        });
    }
    death(line).is_some_and(|rest| {
        let rest = rest.trim_end_matches(" (core dumped)");
        rest.is_empty() || rest.strip_prefix(": ").is_some_and(number)
    })
}
/// Python writes this at the start of a line, behind a progress sign, or behind
/// the file name when the first test of a file dies.
fn python_died(line: &str) -> bool {
    line.contains("Fatal")
        && line
            .split_once("Fatal Python error: ")
            .is_some_and(|(before, _)| {
                before.is_empty()
                    || before.ends_with(['.', 's', 'x', 'X', 'F', 'E'])
                    || before
                        .strip_suffix(' ')
                        .is_some_and(|name| name.contains(".py") && !name.contains(' '))
            })
}
/// `!!!!! KeyboardInterrupt !!!!!` and the other reasons why pytest stops early.
fn pytest_stopped(s: &str) -> bool {
    s.starts_with("!!!")
        && s.ends_with("!!!")
        && [
            "KeyboardInterrupt",
            "Interrupted: ",
            "_pytest.outcomes.Exit: ",
            " stopping after ",
        ]
        .iter()
        .any(|reason| s.contains(reason))
}
#[derive(Default)]
struct Report {
    formats: BTreeSet<&'static str>,
    details: String,
    summaries: String,
    block: Option<&'static str>,
    heading: String,
    incomplete: bool,
    /// Runner whose tests are writing. For Jest with the console indentation,
    /// for pytest 1 in a section that repeats captured output.
    output: Option<(&'static str, usize)>,
    /// Error lines from test output. The final summary proves they were harmless.
    held: String,
    held_by: &'static str,
}
impl Report {
    fn capture(&mut self, format: &'static str, indent: usize) {
        if self.held_by != format {
            self.release();
        }
        self.output = Some((format, indent));
        self.block = None;
    }
    /// No summary followed, so the held lines can be why the runner stopped.
    fn release(&mut self) {
        if !self.held.is_empty() {
            self.incomplete = true;
            self.details.push_str(&std::mem::take(&mut self.held));
        }
    }
    fn line(&mut self, line: &str) {
        // The reader already trimmed the end before dispatch.
        let s = line.trim_start();
        if s.is_empty() {
            return;
        }
        let indent = line.len() - s.len();
        if self
            .output
            .is_some_and(|(format, outer)| format == "jest" && indent <= outer)
        {
            self.output = None;
        }
        // A single cargo test name cannot contain an embedded runner diagnostic.
        // Keep "test result: ..." on the summary path.
        if let Some(name) = s
            .strip_prefix("test ")
            .and_then(|t| t.strip_suffix(" ... ok"))
            && name != "result:"
            && !name.contains(' ')
        {
            self.block = None;
            return;
        }
        if matches!(s, "● Console" | "● Console output" | "● Console Output")
            || s.starts_with("console.")
        {
            let outer = match self.output {
                Some(("jest", outer)) => outer,
                _ => indent,
            };
            self.capture("jest", outer);
            return;
        }
        if s.starts_with("---") && s.contains(" Captured ") {
            self.capture("pytest", 1);
            return;
        }
        if s.contains("Captured ")
            && (s.contains("Captured log")
                || s.contains("Captured stdout")
                || s.contains("Captured stderr"))
        {
            self.block = None;
            return;
        }
        let stripped = if s.starts_with('=') || s.ends_with('=') {
            s.trim_matches('=').trim()
        } else {
            s
        };
        let mut header = false;
        let mut summary = false;
        if s.starts_with("===") {
            self.output = None;
        }
        let python_died = python_died(line);
        // Pytest writes these itself while its tests can still be writing.
        let certain = s.starts_with("INTERNALERROR>")
            || s.starts_with("ERROR: Coverage failure")
            || s.starts_with("FAIL Required test coverage")
            || matches!(self.output, None | Some(("pytest", 0))) && pytest_stopped(s)
            || python_died && self.output != Some(("pytest", 1));
        // npm repeats a failure that the runner already reported.
        let npm = (s.starts_with("npm ERR!") || s.starts_with("npm error "))
            && (self.details.is_empty() || self.block == Some("runner"));
        // Runner failures can follow a successful suite, with no test block.
        let runner = certain
            || npm
            || s.starts_with("FATAL ERROR:")
            || python_died
            || s.starts_with("Segmentation fault")
            || died(line)
            || counted(s, "error was not a part of any test")
            || counted(s, "errors were not a part of any test")
            || s.starts_with("fatal runtime error:")
            || s.starts_with("thread '") && s.ends_with(" has overflowed its stack")
            || s.starts_with("ERROR:")
            || s.starts_with("error:") && !s.starts_with("error: test failed")
            || s.starts_with("error[E")
            || s.starts_with("Error:") && self.block.is_none()
            || s.starts_with("Jest encountered ")
            || s.starts_with("Jest: ")
            || s.starts_with("FAILURE:")
            || s.starts_with("Execution failed for task ")
            || s.starts_with("> Task ") && s.ends_with(" FAILED")
            || s.starts_with("Caused by:") && self.block.is_none()
            || s.starts_with("A worker process ")
            || s.starts_with("Test timeout of ") && self.block.is_none();
        let format = if let Some((format, _)) = self.output
            && runner
            && !certain
        {
            let Some(block) = self.block else {
                self.held_by = format;
                self.held.push_str(line);
                self.held.push('\n');
                return;
            };
            block
        } else if runner {
            self.incomplete = true;
            header = true;
            "runner"
        } else if s.starts_with("FAIL ") || s == "FAIL" || s.starts_with("● ") {
            header = true;
            "jest"
        } else if s.starts_with("Test Suites:")
            || s.starts_with("Tests:")
            || s.starts_with("Snapshots:")
            || s.starts_with("Time:") && self.formats.contains("jest")
        {
            summary = true;
            "jest"
        } else if python_case(s) || s.starts_with("E   ") || s.starts_with("E\t") {
            header = true;
            "pytest"
        } else if s.contains("test session starts")
            || s.contains("short test summary info")
            || matches!(stripped, "FAILURES" | "ERRORS")
        {
            if s.contains("test session starts") {
                self.release();
            }
            self.block = None;
            self.formats.insert("pytest");
            return;
        } else if s.starts_with("collect")
            && counted(
                s.trim_start_matches("collecting ... ")
                    .strip_prefix("collected ")
                    .unwrap_or(""),
                "item",
            )
        {
            self.release();
            self.capture("pytest", 0);
            self.formats.insert("pytest");
            return;
        } else if s
            .strip_prefix("running ")
            .is_some_and(|rest| counted(rest, "test"))
        {
            self.release();
            self.capture("cargo", 0);
            self.formats.insert("cargo");
            return;
        } else if s.starts_with("___") && s.ends_with("___") {
            self.heading = line.to_owned();
            self.block = None;
            return;
        } else if stripped.starts_with(|c: char| c.is_ascii_digit())
            && (stripped.contains(" in ") || s.starts_with('='))
            && [
                " failed",
                " passed",
                " error",
                " skipped",
                " deselected",
                " no tests ran",
            ]
            .iter()
            .any(|w| stripped.contains(w))
        {
            summary = true;
            if self.formats.contains("playwright") && !self.formats.contains("pytest") {
                "playwright"
            } else {
                "pytest"
            }
        } else if playwright_case(s)
            || s.starts_with('[')
                && s.contains(" › ")
                && !s.contains("Running ")
                && self.formats.contains("playwright")
                && !s.starts_with("[1/")
                && !s.split(']').next().unwrap_or("").contains('/')
        {
            header = true;
            "playwright"
        } else if s.starts_with("Running ")
            && (s.contains(" tests using ") || s.contains(" test using "))
        {
            self.block = None;
            self.formats.insert("playwright");
            return;
        } else if starts_number(s)
            && [
                "failed",
                "passed",
                "skipped",
                "flaky",
                "did not run",
                "interrupted",
                "timed out",
            ]
            .iter()
            .any(|w| counted(s, w))
        {
            summary = true;
            "playwright"
        } else if s.starts_with("test ") && s.ends_with("... FAILED")
            || s.starts_with("---- ") && s.ends_with(" stdout ----")
            || s.starts_with("thread '") && s.contains("panicked at")
        {
            header = true;
            "cargo"
        } else if s.starts_with("test result: ") || s.starts_with("error: test failed") {
            summary = true;
            "cargo"
        } else if s.ends_with(" FAILED") && s.contains(" > ") {
            header = true;
            "gradle"
        } else if s.starts_with("BUILD FAILED")
            || s.starts_with("BUILD SUCCESSFUL")
            || s.contains(" tests completed")
            || s.contains(" test completed")
        {
            summary = true;
            "gradle"
        } else if s.starts_with("PASS ")
            || s.starts_with("test ") && s.ends_with("... ok")
            || s.ends_with(" PASSED")
            || s.ends_with(" SKIPPED")
            || s.starts_with("> Task ")
            || s.starts_with("Running ")
            || s.starts_with("Ran all test")
            || s.starts_with("failures:")
            || s.starts_with("Summary of all failing tests")
            || s.starts_with("Captured ")
            || s.starts_with("---")
            || s.starts_with("===")
        {
            self.block = None;
            return;
        } else if self.block.is_some()
            && (line.starts_with(char::is_whitespace)
                || s.starts_with("Error:")
                || s.starts_with("AssertionError")
                || s.starts_with("Caused by:")
                || s.starts_with("assertion ")
                || s.starts_with("left:")
                || s.starts_with("right:")
                || s.starts_with("note:"))
        {
            self.block.unwrap()
        } else {
            return;
        };
        self.formats.insert(format);
        if summary {
            if self.held_by == format && !s.starts_with("error: test failed") {
                self.held.clear();
            }
            self.release();
            self.output = None;
            self.block = None;
            self.summaries.push_str(line);
            self.summaries.push('\n');
        } else {
            if header {
                self.block = Some(format);
            }
            if format == "pytest" && !self.heading.is_empty() {
                self.details.push_str(&std::mem::take(&mut self.heading));
                self.details.push('\n');
            }
            self.details.push_str(line);
            self.details.push('\n');
        }
    }
}
pub fn command(path: &str) -> io::Result<String> {
    use std::os::unix::fs::OpenOptionsExt;
    if private(path) {
        return Err(io::Error::other("private log path"));
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("expected a regular log file"));
    }
    parse(file)
}
pub(crate) fn extract(path: &str) -> io::Result<String> {
    if private(path) {
        return Err(io::Error::other("private log path"));
    }
    let file = files::regular(path)
        .ok_or_else(|| io::Error::other("expected physical relative log file"))?;
    parse(file)
}
fn parse(file: std::fs::File) -> io::Result<String> {
    let mut report = Report::default();
    // Progress updates can go for megabytes without a newline. Keep only a
    // partial record across blocks, including any partial UTF-8 or CSI sequence.
    let mut pending = Vec::new();
    let mut line = |bytes: &mut [u8]| report.line(clean(bytes).trim_end());
    files::blocks(file, |mut bytes| {
        while let Some(i) = memchr::memchr2(b'\r', b'\n', bytes) {
            let (record, rest) = bytes.split_at_mut(i);
            if pending.is_empty() {
                line(record);
            } else {
                pending.extend_from_slice(record);
                line(&mut pending);
                pending.clear();
            }
            bytes = &mut rest[1..];
        }
        pending.extend_from_slice(bytes);
        Ok(())
    })?;
    if !pending.is_empty() {
        line(&mut pending);
    }
    report.release();
    if report.formats.is_empty() {
        return Err(io::Error::other("unknown test log format"));
    }
    if report.incomplete || report.summaries.is_empty() {
        report
            .details
            .push_str("incomplete results: check runner exit status\n");
    }
    report.details.push_str(&report.summaries);
    Ok(report.details)
}
