//! Reuse one verified file snapshot for an explicit set or adjacent queued reads.
use crate::{Buffer, failure, files, records, result};
use memchr::memchr_iter;
use serde_json::Value;
use std::{io::Read, os::unix::fs::MetadataExt};

pub fn path<'a>(cmd: &[&'a str]) -> Option<&'a str> {
    Some(match cmd {
        ["head" | "tail" | "cat", p]
        | ["head" | "tail", "-n", _, p]
        | ["sed", "-n", _, p]
        | ["wc", "-l" | "-c", p]
        | ["grep", "-F" | "-Fn" | "-nF", _, p]
        | ["grep", "-n", "-F", _, p]
        | ["grep", "-F", "-n", _, p] => *p,
        _ => return None,
    })
}

pub struct Snapshot {
    data: Vec<u8>,
}

impl Snapshot {
    pub fn load(path: &str) -> Option<Self> {
        let (mut f, meta) = files::regular_info(path)?;
        // shortcut: large files retain the streaming and reverse-seek implementations.
        if meta.len() > 256 << 10 {
            return None;
        }
        let mut data = vec![0; meta.len() as usize];
        f.read_exact(&mut data).ok()?;
        if f.read(&mut [0]).ok()? != 0 {
            return None;
        }
        let now = f.metadata().ok()?;
        if meta.len() != now.len()
            || meta.mtime() != now.mtime()
            || meta.mtime_nsec() != now.mtime_nsec()
            || meta.ctime() != now.ctime()
            || meta.ctime_nsec() != now.ctime_nsec()
        {
            return None;
        }
        Some(Self { data })
    }

    pub fn read(&self, cmd: &[&str], scratch: &mut Buffer) -> Option<Value> {
        let bytes = &self.data[..];
        let part = match cmd {
            ["head", _] => files::line_range(bytes, &mut 1, 1, 10),
            ["head", "-n", n, _] => files::line_range(bytes, &mut 1, 1, files::number(n)?),
            ["tail", _] | ["tail", "-n", _, _] => {
                let lines = if cmd.len() == 2 {
                    10
                } else {
                    if cmd[2].starts_with('0') {
                        return None;
                    }
                    files::number(cmd[2])?
                };
                let text = bytes.strip_suffix(b"\n").unwrap_or(bytes);
                let start = memchr_iter(b'\n', text)
                    .rev()
                    .nth(lines - 1)
                    .map_or(0, |i| i + 1);
                &bytes[start..]
            }
            ["sed", "-n", s, _] => {
                let (a, b) = files::sed_range(s)?;
                files::line_range(bytes, &mut 1, a, b)
            }
            ["wc", flag, p] => {
                let count = if *flag == "-l" {
                    memchr_iter(b'\n', bytes).count()
                } else {
                    bytes.len()
                };
                return Some(result(0, format!(" {count:7} {p}\n").as_bytes()));
            }
            ["grep", args @ ..] => {
                scratch.0.clear();
                return Some(
                    match records::run("grep", args, scratch, Some(bytes), true)? {
                        Ok(code) => result(code, &scratch.0),
                        Err(e) => failure(e),
                    },
                );
            }
            ["cat", _] => bytes,
            _ => return None,
        };
        Some(result(0, part))
    }
}
