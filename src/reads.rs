//! Bounded reads for a host shell. No parser, worker, mutation or program launch.
const SESSION: bool = false;
const EMBEDDED: bool = true;
mod alternatives;
#[allow(dead_code)] // Only the standalone command follows the caller's locale.
mod collate;
mod diff;
mod files;
mod paths;
#[cfg(target_os = "macos")]
mod ps;
#[allow(dead_code)] // The standalone pipeline dispatcher is not exported.
mod records;
#[allow(dead_code)] // The embedded reader stays on the caller's thread.
mod regions;
#[cfg(target_os = "macos")]
mod sha256;
#[allow(dead_code)]
mod sorted;
pub mod stdio;
mod streams;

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
        // Filters after :: belong to the CLI.
        if args.contains(&"::") {
            return None;
        }
        for stage in args[1..].split(|s| *s == ":::") {
            // The CLI runs all stages and names the failed one on stderr.
            if one(cwd, stage, c, &mut out, &mut None)? != 0 {
                return None;
            }
        }
        0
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
    if matches!(
        tool,
        "basename" | "dirname" | "stat" | "readlink" | "realpath"
    ) {
        return paths::run_in(cwd, tool, args, out)?.ok();
    }
    if tool == "date" {
        return streams::date(args, out)?.ok();
    }
    if tool == "comm" && c {
        return streams::comm(cwd, args, None, out)?.ok();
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
        "grep" | "sed" | "head" | "tail" | "wc" | "cat" | "cut" | "nl" | "rev" | "sort" | "uniq"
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
        return records::run_retaining_grep(tool, &words, out, None, c, Some(original), false)?
            .ok();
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

/// A stage with no file arguments reads only the previous stage's bounded bytes.
/// Returning None hands the entire pipeline back to the shell before output.
pub fn filter(argv: &[&str], input: &[u8], c: bool) -> Option<(u8, Vec<u8>)> {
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
        ["cut", opts @ ..]
            if c || opts.first().is_some_and(|s| s.starts_with("-b"))
                || (input.is_ascii() && !input.contains(&0)) =>
        {
            records::cut_input(opts, input, &mut out)?
        }
        ["sort"] | ["sort", "-u" | "-r"] if c && !input.contains(&0) => records::ordered(
            input,
            argv.last() == Some(&"-u"),
            argv.last() == Some(&"-r"),
            None,
            &mut out,
        )?,
        ["uniq"] | ["uniq", "-c"] if c && !input.contains(&0) => {
            records::uniq(input, argv.len() == 2, &mut out)
        }
        ["wc", "-l"] => files::count(input, "-l", None, &mut out),
        ["sed", "-n", script] => {
            let (start, end) = files::sed_range(script)?;
            out.write_all(files::line_range(input, &mut 1, start, end))
                .map(|_| 0)
        }
        ["grep", flag @ ("-nF" | "-Fn" | "-F" | "-Fc"), needle] => {
            records::run("grep", &[flag, needle, "-"], &mut out, Some(input), c)?
        }
        _ => return None,
    }
    .ok()?;
    Some((code, out.0))
}

#[cfg(test)]
#[test]
fn batch_with_a_miss_goes_to_the_cli_before_output() {
    let dir = std::env::temp_dir().join(format!("jutils-reads-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("a"), "one\ntwo\n").unwrap();
    let run = |line: &str| {
        let argv: Vec<_> = line.split(' ').collect();
        read(&dir, &argv, true, &mut None)
    };
    let hit = run("jutils batch grep -nF two a ::: head -n 1 a");
    let miss = run("jutils batch grep -nF zzz a ::: head -n 1 a");
    let filtered = [
        "jutils batch basename -a a :: rev",
        "jutils batch cat a :: head -n 1",
        "jutils batch git status :: wc -l",
        "jutils grep -nF --block two a",
        "jutils wait --tail 1 file a",
    ]
    .map(|line| (line, run(line)));
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(hit, Some((0, b"2:two\none\n".to_vec())));
    assert_eq!(miss, None);
    for (line, result) in filtered {
        assert_eq!(result, None, "{line}");
    }
}
