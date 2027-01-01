//! What follows `|` in JBash or `::` in a batch, on text in memory.
use crate::{files, named, records, sed, streams};
use std::io::{self, Write};

use crate::records::PREVIEW_BYTES as LIMIT;

pub(crate) struct Buffer(pub(crate) Vec<u8>, usize);

impl Buffer {
    pub(crate) fn limited(bytes: usize) -> Self {
        Self(Vec::new(), bytes.min(LIMIT))
    }

    /// Whoever gets this leaves longer answers to a program.
    #[allow(dead_code)] // Only a shell asks.
    pub(crate) fn short(&self) -> bool {
        self.1 < LIMIT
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
    let mut out = Buffer::default();
    files::preview(*tool == "tail", args, width, c, &mut out)?.ok()?;
    Some(out.0)
}

#[cfg(target_os = "macos")]
pub(crate) fn rg_filtered(
    query: &[&str],
    path: &str,
    stages: &[&str],
    c: bool,
    out: &mut Buffer,
) -> Option<u8> {
    use records::RgHits::{First, Last};

    let (range, hits) = match stages {
        ["cut", range] => (range, First(usize::MAX)),
        ["head", args @ .., "::", "cut", range] => (range, First(head_count(args)?)),
        ["cut", range, "::", "head", args @ ..] => (range, First(head_count(args)?)),
        ["tail", args @ .., "::", "cut", range] | ["cut", range, "::", "tail", args @ ..] => {
            (range, Last(files::excerpt_lines(true, args)?))
        }
        ["tail", args @ ..] => {
            let hits = Last(files::excerpt_lines(true, args)?);
            return records::rg_preview(query, path, hits, None, out)?.ok();
        }
        _ => return None,
    };
    let cut = records::RgCut {
        width: files::number(range.strip_prefix("-c1-")?)?,
        bytes: c,
        check_rest: stages[0] == "cut" && !matches!(hits, First(usize::MAX)),
    };
    records::rg_preview(query, path, hits, Some(cut), out)?.ok()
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
        #[cfg(target_os = "macos")]
        ["rg", args @ ..] => crate::folders::run(args, true, Some(input), &mut out)?,
        _ => return None,
    }
    .ok()?;
    Some((code, out.0))
}
