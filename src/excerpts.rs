//! Reuse one verified file snapshot for an explicit set or adjacent queued reads.
use crate::{Buffer, failure, files, records, result};
use memchr::memchr_iter;
use serde_json::Value;
use std::{io::Read, os::unix::fs::MetadataExt};

pub fn path<'a>(cmd: &[&'a str]) -> Option<&'a str> {
    Some(match cmd {
        [tool @ ("head" | "tail"), flags @ .., p] => {
            files::excerpt_lines(*tool == "tail", flags)?;
            *p
        }
        ["cat", p]
        | ["sed", "-n", _, p]
        | ["wc", "-l" | "-c", p]
        | ["grep", "-F" | "-Fn" | "-nF", _, p]
        | ["grep", "-n", "-F", _, p]
        | ["grep", "-F", "-n", _, p] => *p,
        _ => return None,
    })
}

fn unchanged(f: &std::fs::File, meta: &std::fs::Metadata) -> Option<()> {
    let now = f.metadata().ok()?;
    (meta.len() == now.len()
        && meta.mtime() == now.mtime()
        && meta.mtime_nsec() == now.mtime_nsec()
        && meta.ctime() == now.ctime()
        && meta.ctime_nsec() == now.ctime_nsec())
    .then_some(())
}

// A pair of short previews only needs the ends, even on a very large file.
pub fn ends(a: &[&str], b: &[&str], scratch: &mut Buffer) -> Option<(Value, Value)> {
    let reverse = a.first() == Some(&"tail");
    let (head, tail) = if reverse { (b, a) } else { (a, b) };
    let (["head", first @ .., path], ["tail", last @ .., other]) = (head, tail) else {
        return None;
    };
    let first = files::excerpt_lines(false, first)?;
    let last = files::excerpt_lines(true, last)?;
    if path != other || first > 128 || last > 128 {
        return None;
    }
    let (mut f, meta) = files::regular_info(path)?;
    // Two windows and a seek cost more than one small snapshot.
    if meta.len() <= 32 << 10 {
        let file = Snapshot::capture(f, meta)?;
        return Some((file.read(a, scratch)?, file.read(b, scratch)?));
    }
    let mut preview = |tail, n| {
        scratch.0.clear();
        match files::window(&mut f, tail, 1, n, scratch, &mut [0; 8192]) {
            Ok(code) => result(code, &scratch.0),
            Err(err) => failure(err),
        }
    };
    let pair = (preview(false, first), preview(true, last));
    unchanged(&f, &meta)?;
    Some(if reverse { (pair.1, pair.0) } else { pair })
}

pub struct Snapshot {
    data: Vec<u8>,
}

impl Snapshot {
    pub fn load(path: &str) -> Option<Self> {
        let (f, meta) = files::regular_info(path)?;
        Self::capture(f, meta)
    }

    fn capture(mut f: std::fs::File, meta: std::fs::Metadata) -> Option<Self> {
        // shortcut: large files retain the streaming and reverse-seek implementations.
        if meta.len() > 256 << 10 {
            return None;
        }
        let mut data = vec![0; meta.len() as usize];
        f.read_exact(&mut data).ok()?;
        if f.read(&mut [0]).ok()? != 0 {
            return None;
        }
        unchanged(&f, &meta)?;
        Some(Self { data })
    }

    pub fn read(&self, cmd: &[&str], scratch: &mut Buffer) -> Option<Value> {
        let bytes = &self.data[..];
        let part = match cmd {
            ["head", flags @ .., _] => {
                files::line_range(bytes, &mut 1, 1, files::excerpt_lines(false, flags)?)
            }
            ["tail", flags @ .., _] => {
                let lines = files::excerpt_lines(true, flags)?;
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

#[test]
fn tail_before_head_preserves_order_and_each_output_limit() {
    use std::{fs, path::Path};
    let dir = tempfile::tempdir_in(".").unwrap();
    let file = Path::new(dir.path().file_name().unwrap()).join("log");
    let p = file.to_str().unwrap();
    let tail = ["tail", "-1", p];
    let head = ["head", "-n", "1", p];
    let mut scratch = Buffer::default();
    for n in [0, 32 << 10, 256 << 10] {
        fs::write(p, format!("first\n{}\nlast", "x".repeat(n))).unwrap();
        assert_eq!(
            ends(&tail, &head, &mut scratch).unwrap(),
            (result(0, b"last"), result(0, b"first\n"))
        );
    }
    fs::write(p, format!("{}\nlast", "x".repeat(256 << 10))).unwrap();
    let (a, b) = ends(&head, &tail, &mut scratch).unwrap();
    assert_eq!(a["status"], 2);
    assert_eq!(b, result(0, b"last"));
    assert!(path(&["tail", "-05", p]).is_none());
}
