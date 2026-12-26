//! Bounded reads for a host shell. No parser, worker, mutation or program launch.
const SESSION: bool = false;
const EMBEDDED: bool = true;
mod alternatives;
mod diff;
mod files;
mod paths;
#[cfg(target_os = "macos")]
mod ps;
#[allow(dead_code)] // The standalone pipeline dispatcher is not exported.
mod records;
#[cfg(target_os = "macos")]
mod sha256;

use std::{
    fs,
    io::{self, Write},
    path::Path,
};

const LIMIT: usize = 8 << 20;

#[derive(Default)]
struct Buffer(Vec<u8>);

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > LIMIT - self.0.len() {
            return Err(io::Error::other("delegate large output"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Prepare a complete read before committing any output. The host checks command
/// identity, shell options, environment and descriptors. None means run normally.
pub fn read(
    cwd: &Path,
    argv: &[&str],
    c: bool,
    original: &mut Option<fs::File>,
) -> Option<(u8, Vec<u8>)> {
    let (&tool, args) = argv.split_first()?;
    let mut out = Buffer::default();
    let code = if tool == "jutils" && args.first() == Some(&"batch") {
        let mut status = 0;
        for stage in args[1..].split(|s| *s == ":::") {
            status = one(cwd, stage, c, &mut out, &mut None)?;
            if status != 0 {
                break;
            }
        }
        status
    } else if tool == "jutils" {
        one(cwd, args, c, &mut out, original)?
    } else {
        one(cwd, argv, c, &mut out, original)?
    };
    Some((code, out.0))
}

fn input(cwd: &Path, name: &str) -> Option<std::path::PathBuf> {
    if name.is_empty() || name.starts_with(['-', '+']) || name.ends_with('/') {
        return None;
    }
    Some(cwd.join(name))
}

fn one(
    cwd: &Path,
    argv: &[&str],
    c: bool,
    out: &mut Buffer,
    original: &mut Option<fs::File>,
) -> Option<u8> {
    let (&tool, args) = argv.split_first()?;
    #[cfg(target_os = "macos")]
    if tool == "shasum" {
        return sha256::run(cwd, args, out)?.ok();
    }
    if tool == "wc"
        && let ["-l", names @ ..] = args
        && names.len() > 1
    {
        return files::line_totals(cwd, names, out)?.ok();
    }
    if tool == "ls" {
        let (flags, name) = match args {
            [] => (&[][..], "."),
            [flag] if flag.starts_with('-') => (args, "."),
            [flags @ .., path] if !path.is_empty() && !path.starts_with(['-', '!', '(']) => {
                (flags, *path)
            }
            _ => return None,
        };
        let dir = cwd.join(name);
        let mut absolute = flags.to_vec();
        absolute.push(dir.to_str()?);
        return files::run(tool, &absolute, c, out)?.ok();
    }
    if !matches!(
        tool,
        "grep" | "sed" | "head" | "tail" | "wc" | "cat" | "cut" | "nl"
    ) {
        return None;
    }
    let (&name, flags) = args.split_last()?;
    let path = input(cwd, name)?;
    let absolute = path.to_str()?;
    if tool == "wc" {
        let flag = match flags {
            [] if c => "-lwc",
            ["-w"] if c => "-w",
            [flag @ ("-l" | "-c" | "-cl" | "-lc")] => flag,
            _ => return None,
        };
        return files::file_count(files::regular(absolute)?, flag, name, out)?.ok();
    }
    let mut words = flags.to_vec();
    words.push(absolute);
    if tool == "grep" {
        return records::run_retaining_grep(tool, &words, out, None, c, original)?.ok();
    }
    files::run(tool, &words, c, out)?.ok()
}

/// Stream cat FILE | wc -l through the CLI counter without staging the file.
pub fn count_lines(cwd: &Path, name: &str) -> Option<Vec<u8>> {
    let path = input(cwd, name)?;
    let mut out = Vec::with_capacity(9);
    files::count(files::regular(path.to_str()?)?, "-l", None, &mut out).ok()?;
    Some(out)
}

/// Apply the same byte translations as the CLI to an already bounded pipeline.
pub fn translate(args: &[&str], input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Buffer::default();
    files::translate(args, input, &mut out)?.ok()?;
    Some(out.0)
}
