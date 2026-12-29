//! What follows `|` in JBash or `::` in a batch, on text in memory.
use crate::{files, named, records, sed, streams};
use std::io::{self, Write};

const LIMIT: usize = 8 << 20;

pub(crate) struct Buffer(pub(crate) Vec<u8>, usize);

impl Buffer {
    pub(crate) fn limited(bytes: usize) -> Self {
        Self(Vec::new(), bytes.min(LIMIT))
    }
}

impl Default for Buffer {
    fn default() -> Self {
        Self::limited(LIMIT)
    }
}

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.1 - self.0.len() {
            return Err(io::Error::other("delegate large output"));
        }
        // A partial first block would otherwise double just short of each full block boundary.
        if bytes.len() >= 8192 && !self.0.is_empty() && bytes.len() > self.0.capacity() {
            let target = (self.0.len() + bytes.len()).next_power_of_two();
            self.0.reserve_exact(target - self.0.len());
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_partial_tail_block_does_not_double_the_output_allocation() {
    let block = vec![b'x'; 128 * 1024];
    let mut out = Buffer::default();
    out.write_all(&block[8192..]).unwrap();
    for _ in 1..8 {
        out.write_all(&block).unwrap();
    }
    out.write_all(&block[..8192]).unwrap();
    assert_eq!(out.0.len(), 1 << 20);
    assert!(out.0.capacity() <= 1 << 20, "{}", out.0.capacity());
}

/// Keep only the requested prefix as head or tail produces blocks. A failed
/// validation discards the private buffer before the caller delegates.
pub(crate) fn preview(source: &[&str], filter: &[&str], c: bool) -> Option<Vec<u8>> {
    let [tool @ ("head" | "tail"), args @ ..] = source else {
        return None;
    };
    let ["cut", flag] = filter else { return None };
    let width = files::number(flag.strip_prefix("-c1-")?)?;
    let mut cut = Prefix {
        out: Buffer::default(),
        width,
        left: width,
        c,
    };
    files::excerpt(*tool == "tail", args, &mut cut)?.ok()?;
    // BSD cut adds a newline at EOF only after reaching the last column.
    if cut.left == 0 {
        cut.out.write_all(b"\n").ok()?;
    }
    Some(cut.out.0)
}

struct Prefix {
    out: Buffer,
    width: usize,
    left: usize,
    c: bool,
}

impl Write for Prefix {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let ascii = self.c || bytes.is_ascii();
        if !self.c && memchr::memchr(0, bytes).is_some() {
            return Err(io::Error::other("delegate binary input"));
        }
        for row in records::split(bytes) {
            let line = records::body(row);
            let (take, columns) = if ascii {
                let n = self.left.min(line.len());
                (n, n)
            } else {
                // A multibyte character crossing a block boundary needs the regular reader.
                let text = std::str::from_utf8(line).map_err(io::Error::other)?;
                let end = text
                    .char_indices()
                    .nth(self.left)
                    .map_or(line.len(), |(i, _)| i);
                (end, text[..end].chars().count())
            };
            self.out.write_all(&line[..take])?;
            self.left -= columns;
            if row.len() != line.len() {
                self.out.write_all(b"\n")?;
                self.left = self.width;
            }
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Only for a batch. A shell pipe can terminate its writer early.
pub(crate) fn head_count(args: &[&str]) -> Option<usize> {
    let count = match args {
        [] => "10",
        ["-n", count] => count,
        [flag] => flag.strip_prefix("-n").or_else(|| flag.strip_prefix('-'))?,
        _ => return None,
    };
    files::number(count)
}

pub(crate) fn head<'a>(args: &[&str], text: &'a [u8]) -> Option<&'a [u8]> {
    Some(files::line_range(text, &mut 1, 1, head_count(args)?))
}

/// A stage with no file arguments reads only the previous stage's bounded bytes.
/// Returning None hands the entire pipeline back to the shell before output.
pub fn run(argv: &[&str], input: &[u8], c: bool) -> Option<(u8, Vec<u8>)> {
    let mut out = Buffer::default();
    let code = match argv {
        ["tr", args @ ..] if c => files::translate(args, input, &mut out)?,
        // An ASCII separator cannot occur inside another UTF-8 character.
        ["tr", args @ ..]
            if matches!(
                args,
                ["-d", " " | "\\t" | "\\n" | "\\r" | "\\r\\n" | "\\n\\r"]
                    | ["\\n" | "\\t" | "\\r", "," | " " | "\\n" | "\\t"]
            ) && std::str::from_utf8(input).is_ok() =>
        {
            files::translate(args, input, &mut out)?
        }
        ["rev"] => streams::reverse(input, c, &mut out)?,
        ["cut", opts @ ..] if c || opts.first().is_some_and(|s| s.starts_with("-b")) => {
            records::cut_bytes(opts, input, &mut out)?
        }
        ["cut", opts @ ..] if !input.contains(&0) => {
            records::cut_text(opts, std::str::from_utf8(input).ok()?, &mut out)?
        }
        ["tail", args @ ..] => out.write_all(files::tail_of(args, input)?).map(|()| 0),
        ["sort", options @ ..] => {
            records::sort_text(options, input, files::collator(c)?.as_ref(), &mut out)?
        }
        ["uniq"] | ["uniq", "-c"] if !input.contains(&0) => match files::collator(c)? {
            None => records::uniq(input, argv.len() == 2, &mut out),
            Some(own) => records::collated_uniq(input, argv.len() == 2, &own, &mut out)?,
        },
        ["wc", "-l"] => files::count(input, "-l", None, &mut out),
        ["sed", args @ ..] => {
            if let ["-n", script] = args
                && let Some((start, end)) = files::sed_range(script)
            {
                out.write_all(files::line_range(input, &mut 1, start, end))
                    .map(|_| 0)
            } else {
                sed::run(args, !c, input, &mut out)?
            }
        }
        ["grep", args @ ..] => named::stream(args, !c, input, &mut out)?,
        _ => return None,
    }
    .ok()?;
    Some((code, out.0))
}
