//! Bounded reads for a host shell. No parser, worker, mutation or program launch.
const SESSION: bool = false;
const EMBEDDED: bool = true;
mod alternatives;
#[cfg(target_os = "macos")]
#[allow(dead_code)] // Writing and starting Git belong to the standalone command.
mod caller;
#[allow(dead_code)] // Only the standalone command follows the caller's locale.
mod collate;
#[cfg(target_os = "macos")]
#[allow(dead_code)] // The size of a small file matters to the index of a project.
mod crowd;
mod diff;
mod files;
mod filters;
#[cfg(target_os = "macos")]
#[allow(dead_code)] // Starting ripgrep belongs to the standalone command.
mod folders;
#[cfg(target_os = "macos")]
#[allow(dead_code)] // Starting Git belongs to the standalone command.
mod git_config;
#[cfg(target_os = "macos")]
#[allow(dead_code)] // Only a batch keeps what it reads.
mod held;
#[cfg(target_os = "macos")]
#[allow(dead_code)] // The standalone command also searches, and it answers for its own folder.
mod history;
#[allow(dead_code)] // Folders belong to the standalone command.
mod lines;
#[cfg(target_os = "macos")]
mod ls;
#[allow(dead_code)]
mod named;
mod paths;
#[cfg(target_os = "macos")]
mod ps;
#[allow(dead_code)] // The standalone pipeline dispatcher is not exported.
mod records;
#[cfg(target_os = "macos")]
#[allow(dead_code)] // Showing an answer piece by piece belongs to the standalone command.
mod recursive;
#[allow(dead_code)] // The embedded reader stays on the caller's thread.
mod regions;
#[cfg(target_os = "macos")]
mod rules;
mod sed;
#[cfg(target_os = "macos")]
mod sha256;
#[allow(dead_code)]
mod sorted;
#[cfg(target_os = "macos")]
#[allow(dead_code)] // See above.
mod stamp;
pub mod stdio;
mod streams;
#[allow(dead_code)]
mod tree;

use filters::Buffer;
pub use filters::run as filter;
pub use folders::last_piece;
pub use paths::current_dir;
#[cfg(target_os = "macos")]
pub use paths::physical;
use std::{fs, io, path::Path};

/// Let the shell defer explicit native commands before opening a private input.
pub fn private_path(path: &[u8]) -> bool {
    path.split(|&b| b == b'/').any(files::privacy::component)
}

/// The exit code of this Git for the arguments after its name, and what it would print, read from
/// the repository and its files alone. The folder and the exported variables are those of the
/// shell. `output` is the device and number of the regular file that takes the answer.
#[cfg(target_os = "macos")]
pub fn git(
    cwd: &Path,
    program: &Path,
    variables: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
    args: &[&str],
    output: Option<(u64, u64)>,
) -> Option<(u8, Vec<u8>)> {
    use history::{difference, status};
    let caller = status::Caller {
        folder: cwd,
        vars: history::Variables::new(variables),
        git: program.to_path_buf(),
        output,
        shell: true,
    };
    if difference::form(args).is_some() {
        return difference::read_for(caller, args, &mut None);
    }
    let answer = if status::form(args).is_some()
        || matches!(args, ["ls-files", ..] | ["-C", _, "ls-files", ..])
    {
        status::read_for(caller, args, &mut None)
    } else {
        history::answer_in(cwd, program, &caller.vars, args)
    };
    answer.map(|answer| (0, answer))
}

/// Whether these arguments of Git are about the state of the files or a search in the history, in a
/// form that the standalone command knows. It hands over to the first Git on PATH when it finds that
/// it can not answer.
#[cfg(target_os = "macos")]
pub fn git_state(args: &[&str]) -> bool {
    history::status::form(args).is_some()
        || history::difference::form(args).is_some()
        || history::grep::form(args).is_some()
        || history::search::form(args).is_some()
}

/// What ripgrep would print for the arguments after its name, for a shell in the folder `cwd`.
///
/// `output` is the device and number of the regular file that takes the answer, which ripgrep
/// leaves out. `quiet` says that nobody writes to standard input, so that a search without a
/// path starts in the folder. `enough` gets each piece of the answer, from any of the files and
/// several threads, and says when nobody reads any more. ripgrep with several threads stops then
/// as well.
#[cfg(target_os = "macos")]
pub fn rg(
    cwd: &Path,
    args: &[&str],
    output: Option<(u64, u64)>,
    quiet: bool,
    enough: Option<&(dyn Fn(&[u8]) -> bool + Sync)>,
) -> Option<Search> {
    let shell = folders::Shell {
        cwd,
        target: output,
        enough,
        end: Default::default(),
        errors: Default::default(),
    };
    let mut out = Buffer::default();
    let code = folders::run_in(Some(&shell), args, quiet, None, None, &mut out)?.ok()?;
    let folders::End {
        early,
        threads,
        unread,
    } = shell.end.get();
    Some(Search {
        code,
        bytes: out.0,
        early,
        threads,
        unread,
        errors: match shell.errors.take() {
            text if text.is_empty() => Vec::new(),
            text => vec![(0, text.into())],
        },
    })
}

/// Whether macOS grep searches folders with the arguments after its name.
pub fn recursive(args: &[&str]) -> bool {
    tree::recursive(args)
}

/// Whether the standalone command finds the parts of lines that these arguments of grep ask for
/// sooner than macOS grep, also in a large file.
#[cfg(target_os = "macos")]
pub fn grep_parts(args: &[&str]) -> bool {
    named::quick(args)
}

/// What macOS grep would print for the arguments after its name when they ask for folders, for a
/// shell in the folder `cwd`. It never reads the file `output`. `enough` gets each piece of the
/// answer in order and says when nobody reads any more. If that reader gets the messages too, the
/// lines come to it in blocks of the size `block`, otherwise that is 1.
#[cfg(target_os = "macos")]
pub fn grep_folders(
    cwd: &Path,
    args: &[&str],
    c: bool,
    output: Option<(u64, u64)>,
    block: usize,
    enough: Option<&(dyn Fn(&[u8]) -> bool + Sync)>,
) -> Option<Search> {
    let found = recursive::inside(cwd, args, !c, output, block, enough)?;
    Some(Search {
        code: found.code,
        bytes: found.bytes,
        early: found.early,
        threads: true,
        unread: 141,
        errors: found.errors,
    })
}

/// The answer of a search.
#[cfg(target_os = "macos")]
pub struct Search {
    pub code: u8,
    pub bytes: Vec<u8>,
    /// It stopped before it had seen everything.
    pub early: bool,
    /// ripgrep has several threads for this. It ends with 0 when its reader leaves.
    pub threads: bool,
    /// The code of ripgrep when its reader leaves before it has all of the answer.
    pub unread: u8,
    /// What the program says about its paths on standard error, each with the bytes of the
    /// answer before it. ripgrep says it before the rest.
    pub errors: Vec<(usize, Vec<u8>)>,
}

/// Whether this input is one that ripgrep does not search without being told to.
#[cfg(target_os = "macos")]
pub fn rg_ignores(input: std::os::fd::RawFd) -> bool {
    folders::quiet(input)
}

/// Prepare a complete read before committing any output. The host checks command
/// identity, shell options, environment and descriptors. None means run normally.
pub fn read(
    cwd: &Path,
    argv: &[&str],
    c: bool,
    original: &mut Option<fs::File>,
) -> Option<(u8, Vec<u8>)> {
    read_limited(cwd, argv, c, original, usize::MAX)
}

/// Delegate without emitting a prefix if the host would reject this much output.
pub fn read_limited(
    cwd: &Path,
    argv: &[&str],
    c: bool,
    original: &mut Option<fs::File>,
    max_bytes: usize,
) -> Option<(u8, Vec<u8>)> {
    let (&tool, args) = argv.split_first()?;
    let mut out = Buffer::limited(max_bytes);
    let code = if tool == "jutils" && args.first() == Some(&"batch") {
        batch(&args[1..], |stage| {
            // The CLI runs all stages and names the failed one on stderr.
            if let Some(at) = stage.iter().position(|s| *s == "::") {
                clipped(cwd, &stage[..at], &stage[at + 1..], c, &mut out)?;
            } else if one(cwd, stage, c, &mut out, &mut None)? != 0 {
                return None;
            }
            Some(())
        })?;
        0
    } else if tool == "rg" || tool == "jutils" && args.first() == Some(&"rg") {
        // Standalone rg has its own SIGPIPE and output descriptor handling.
        return None;
    } else if tool == "jutils" {
        one(cwd, args, c, &mut out, original)?
    } else {
        one(cwd, argv, c, &mut out, original)?
    };
    Some((code, out.0))
}

fn batch(args: &[&str], mut run: impl FnMut(&[&str]) -> Option<()>) -> Option<()> {
    let mut stages = args.split(|s| *s == ":::");
    let first = stages.next()?;
    // The CLI repeats every read on fallback. Check later stages before opening the first file.
    if !stages.clone().all(possible_stage) {
        return None;
    }
    run(first)?;
    stages.try_for_each(run)
}

// Only rule out shapes that one or clipped cannot handle. Leave file checks to the reader.
fn possible_stage(stage: &[&str]) -> bool {
    if let Some(at) = stage.iter().position(|s| *s == "::") {
        let filter = &stage[at + 1..];
        return match (&stage[..at], filter) {
            #[cfg(target_os = "macos")]
            (["rg", query @ .., name], ["head" | "tail" | "cut", ..]) => {
                !query.is_empty() && mixed_query(query, filter) && tree::rg_path(name)
            }
            (["head" | "tail", ..], ["cut", _]) => true,
            (["cat", _] | ["grep", ..], ["head" | "tail", ..]) => !filter.contains(&"::"),
            _ => false,
        };
    }
    match stage {
        ["rg"] | ["rg", _] => false,
        ["ls" | "shasum" | "date" | "comm", ..] => true,
        ["basename" | "dirname" | "stat", ..] => true,
        ["readlink" | "realpath", ..] => true,
        [tool, ..] => file_tool(tool),
        [] => false,
    }
}

fn file_tool(tool: &str) -> bool {
    matches!(
        tool,
        "grep"
            | "rg"
            | "sed"
            | "head"
            | "tail"
            | "wc"
            | "cat"
            | "cut"
            | "nl"
            | "rev"
            | "sort"
            | "uniq"
    )
}

/// Apply an already resolved cut stage to a regular head or tail input.
pub fn preview(cwd: &Path, source: &[&str], filter: &[&str], c: bool) -> Option<Vec<u8>> {
    let (&name, flags) = source.split_last()?;
    let path = input(cwd, name)?;
    let mut words = flags.to_vec();
    words.push(path.to_str()?);
    filters::preview(&words, filter, c)
}

/// A single batch search whose host can report a miss without starting the CLI.
#[cfg(target_os = "macos")]
pub fn single_search(cwd: &Path, stage: &[&str], c: bool) -> Option<(u8, Vec<u8>)> {
    let at = stage.iter().position(|s| *s == "::")?;
    let filter = &stage[at + 1..];
    if stage.contains(&":::") || !filter.contains(&"head") {
        return None;
    }
    let mut out = Buffer::default();
    let code = search(cwd, &stage[..at], filter, c, &mut out, true)?;
    Some((code, out.0))
}

// Mixed batches leave explicit -N and bare queries without tail to the CLI.
#[cfg(target_os = "macos")]
fn mixed_query(query: &[&str], filter: &[&str]) -> bool {
    !matches!(query, ["-N", _]) && (query.len() != 1 || filter.contains(&"tail"))
}

#[cfg(target_os = "macos")]
fn search(
    cwd: &Path,
    source: &[&str],
    filter: &[&str],
    c: bool,
    out: &mut Buffer,
    report_miss: bool,
) -> Option<u8> {
    let ["rg", query @ .., name] = source else {
        return None;
    };
    if !report_miss && !mixed_query(query, filter) {
        return None;
    }
    if !tree::rg_path(name) || std::env::var_os("RIPGREP_CONFIG_PATH").is_some() {
        return None;
    }
    let path = input(cwd, name)?;
    let path = path.to_str()?;
    match filter {
        ["head", args @ ..] if !args.contains(&"::") => {
            let n = filters::head_count(args)?;
            records::rg_preview(query, path, records::RgHits::First(n), None, out)?.ok()
        }
        _ => filters::rg_filtered(query, path, filter, c, out),
    }
}

fn clipped(cwd: &Path, source: &[&str], filter: &[&str], c: bool, out: &mut Buffer) -> Option<()> {
    use std::io::Write;
    #[cfg(target_os = "macos")]
    if source.first() == Some(&"rg") {
        return (search(cwd, source, filter, c, out, false)? == 0).then_some(());
    }
    if filter.first() == Some(&"cut") {
        return out.write_all(&preview(cwd, source, filter, c)?).ok();
    }
    let mut text = Buffer::default();
    if !matches!(filter.first(), Some(&"head" | &"tail")) || filter.contains(&"::") {
        return None;
    }
    let status = match source {
        ["cat", _] => one(cwd, source, c, &mut text, &mut None)?,
        [
            "grep",
            "-n" | "-F" | "-nF" | "-Fn" | "-E" | "-nE",
            pattern,
            _,
        ] if !pattern.starts_with('-') => named::run(cwd, &source[1..], !c, &mut text)?.ok()?,
        _ => return None,
    };
    if status != 0 {
        return None;
    }
    let rows = match filter {
        ["head", args @ ..] => filters::head(args, &text.0)?,
        ["tail", args @ ..] if !args.iter().any(|a| a.starts_with('+')) => {
            files::tail_of(args, &text.0)?
        }
        _ => return None,
    };
    out.write_all(rows).ok()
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
    if matches!(tool, "ls" | "stat" | "readlink" | "realpath")
        && (files::privacy::private(cwd.to_str()?)
            || args.iter().any(|s| files::privacy::private(s)))
    {
        return None;
    }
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
    if tool == "wc" && c && !files::wc_keeps(args) {
        return None;
    }
    if tool == "wc"
        && let ["-l", names @ ..] = args
        && names.len() > 1
    {
        return files::line_totals(cwd, names, out)?.ok();
    }
    #[cfg(target_os = "macos")]
    if tool == "ls" {
        return ls::run(cwd, args, c, out)?.ok();
    }
    if !file_tool(tool) {
        return None;
    }
    if tool == "grep" {
        return grep(cwd, args, c, out, original);
    }
    if tool == "cat" && args.len() > 1 && !args.iter().any(|name| name.starts_with('-')) {
        for name in args {
            let mut file = files::regular(input(cwd, name)?.to_str()?)?;
            io::copy(&mut file, out).ok()?;
        }
        return Some(0);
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
        return files::file_count(files::by_blocks(absolute)?, flag, name, out)?.ok();
    }
    let mut words = flags.to_vec();
    words.push(absolute);
    let before = out.0.len();
    if let Some(done) = files::run(tool, &words, c, out) {
        return done.ok();
    }
    if tool != "sed" {
        return None;
    }
    out.0.truncate(before);
    sed::file(cwd, args, !c, out)?.ok()
}

fn grep(
    cwd: &Path,
    args: &[&str],
    c: bool,
    out: &mut Buffer,
    original: &mut Option<fs::File>,
) -> Option<u8> {
    let before = out.0.len();
    let (&name, flags) = args.split_last()?;
    let mut words = flags.to_vec();
    let path = input(cwd, name)?;
    words.push(path.to_str()?);
    let one = records::run_retaining_grep("grep", &words, out, None, c, Some(original), false);
    if let Some(result) = one {
        return result.ok();
    }
    out.0.truncate(before);
    named::within(cwd, args, !c, out.short(), out)?.ok()
}

/// Stream cat FILE | wc -l through the CLI counter without staging the file.
pub fn count_lines(cwd: &Path, name: &str) -> Option<Vec<u8>> {
    let path = input(cwd, name)?;
    let mut out = Vec::with_capacity(9);
    files::count(files::by_blocks(path.to_str()?)?, "-l", None, &mut out).ok()?;
    Some(out)
}

#[test]
fn reads_by_blocks_take_a_large_log_and_whole_reads_leave_it() {
    let tmp = tempfile::tempdir().unwrap();
    let log = tmp.path().join("log");
    let rows = (9 << 20) / 64;
    let text: String = (1..=rows).map(|n| format!("{n:063}\n")).collect();
    fs::write(&log, text).unwrap();
    let answer = |line: &str| {
        let argv: Vec<_> = line.split(' ').collect();
        read(tmp.path(), &argv, true, &mut None).map(|(status, out)| {
            assert_eq!(status, 0, "{line}");
            String::from_utf8(out).unwrap()
        })
    };
    let row = |n: usize| format!("{n:063}\n");
    for (line, wanted) in [
        ("head -n 2 log", row(1) + &row(2)),
        ("tail -n 1 log", row(rows)),
        ("tail -c 3 log", row(rows)[61..].to_string()),
        ("sed -n 140000,140001p log", row(140_000) + &row(140_001)),
        ("wc -l log", format!(" {rows:7} log\n")),
    ] {
        assert_eq!(answer(line).as_deref(), Some(&*wanted), "{line}");
    }
    let total = format!("{rows:8}\n").into_bytes();
    assert_eq!(count_lines(tmp.path(), "log"), Some(total));
    // More than the shell holds: the whole text, or one line that is too long for an answer.
    for line in ["cat log", "grep -c 0 log", "head -n 140000 log"] {
        assert!(answer(line).is_none(), "{line}");
    }
    fs::write(&log, vec![b'x'; 9 << 20]).unwrap();
    for line in ["head -n 1 log", "tail -n 1 log", "sed -n 1p log"] {
        assert!(answer(line).is_none(), "{line}");
    }
    // Reading through a file of any size would hold up the shell.
    let sparse = fs::File::options().write(true).open(&log).unwrap();
    sparse.set_len((64 << 20) + 1).unwrap();
    for line in ["wc -l log", "sed -n 1p log", "tail -c 3 log"] {
        assert!(answer(line).is_none(), "{line}");
    }
}

#[test]
fn oversized_numbered_grep_delegates_before_reading_the_entire_file() {
    use std::io::{Read, Seek};
    let tmp = tempfile::tempdir().unwrap();
    let row = format!("hit{:60}\n", "");
    let size = 8 << 20;
    fs::write(tmp.path().join("log"), row.repeat(size / row.len())).unwrap();
    let mut original = None;
    let args = ["grep", "-n", "hit", "log"];
    assert!(read(tmp.path(), &args, true, &mut original).is_none());
    let mut log = original.unwrap();
    assert!(log.stream_position().unwrap() < size as u64);
    log.rewind().unwrap();
    assert_eq!(io::read_to_string(log.take(3)).unwrap(), "hit");
}

#[cfg(test)]
fn preview_in(dir: &Path) -> impl Fn(&str, bool, usize) -> Option<(u8, Vec<u8>)> + '_ {
    move |line, c, limit| {
        let argv: Vec<_> = line.split(' ').collect();
        read_limited(dir, &argv, c, &mut None, limit)
    }
}

#[test]
fn an_impossible_late_stage_skips_every_earlier_read() {
    for last in [
        "git status",
        "rg --files",
        "sed -n 1p log :: head -1",
        "rg hit log :: head -1",
        "rg -N hit log :: cut -c1-4 :: head -1",
    ] {
        let line = format!("rg -nF hit log :: head -1 ::: wc -l log ::: {last}");
        let args: Vec<_> = line.split_whitespace().collect();
        assert!(batch(&args, |_| panic!("read before refusing {last}")).is_none());
    }
}

#[cfg(target_os = "macos")]
#[test]
fn an_unnumbered_miss_delegates_without_scanning_the_whole_log_twice() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log");
    fs::write(&path, b"normal message\n").unwrap();
    let run = preview_in(dir.path());
    for flag in ["", "-N "] {
        for (pattern, expected) in [
            ("entry|warning", (1, Vec::new())),
            ("normal", (0, b"normal message\n".to_vec())),
        ] {
            let line = format!("rg {flag}{pattern} log :: head -5");
            let stage: Vec<_> = line.split_whitespace().collect();
            assert_eq!(single_search(dir.path(), &stage, true), Some(expected));
            let mixed = format!("jutils batch {line} ::: cat log");
            assert_eq!(run(&mixed, true, 100), None);
        }
    }
    let tail = "jutils batch rg -nF normal log :: head -1 ::: rg normal log :: tail -1";
    assert_eq!(
        run(tail, true, 100),
        Some((0, b"1:normal message\nnormal message\n".to_vec()))
    );
    let stages = ["rg", "a", "log", "::", "head", ":::", "cat", "log"];
    assert_eq!(single_search(dir.path(), &stages, true), None);
}

#[test]
fn last_matches_preview_keeps_order_and_honors_the_final_limit() {
    let dir = tempfile::tempdir().unwrap();
    let mut log = b"skip\nice\n".to_vec();
    log.extend(vec![b'x'; (128 << 10) - log.len() - 1]);
    log.extend_from_slice("ice\nété ice\nskip\nfinal".as_bytes());
    fs::write(dir.path().join("log"), &log).unwrap();
    let run = preview_in(dir.path());
    let suffix = "jutils batch rg -n ice|final log :: tail -3 :: cut -c1-4";
    let first = "jutils batch rg -n ice|final log :: cut -c1-4 :: tail -n 3";
    for line in [suffix, first] {
        assert_eq!(run(line, true, 15), Some((0, "3:xx\n4:é\n6:fi\n".into())));
        assert_eq!(run(line, false, 16), Some((0, "3:xx\n4:ét\n6:fi\n".into())));
        assert_eq!(run(line, false, 15), None);
    }
    let bare = "jutils batch rg ice|final log :: tail -2";
    assert_eq!(run(bare, true, 16), Some((0, "été ice\nfinal\n".into())));
    for tail in ["+1", "-0", "-010", "-129", "-f", "-c4"] {
        let cmd = format!("jutils batch rg -nF ice log :: tail {tail}");
        assert_eq!(run(&cmd, true, 100), None, "{tail}");
    }
    log[0] = 0;
    fs::write(dir.path().join("log"), log).unwrap();
    assert_eq!(run(suffix, true, 15), None);
    let mut sparse = b"ice\n".to_vec();
    sparse.extend(b"x\n".repeat(70_000));
    sparse.extend_from_slice(b"ice\nice\n");
    sparse.extend(b"x\n".repeat(4096));
    sparse.extend_from_slice(b"ice");
    fs::write(dir.path().join("log"), sparse).unwrap();
    let gaps = "jutils batch rg -n ^ice$ log :: tail -3";
    assert_eq!(
        run(gaps, true, 30),
        Some((0, b"70002:ice\n70003:ice\n74100:ice\n".to_vec()))
    );
}

#[test]
fn batch_preview_cuts_only_selected_rows_and_delegates_as_a_unit() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("log"), "skip\néclair\nfinal").unwrap();
    let preview = preview_in(dir.path());
    let line = "jutils batch tail -2 log :: cut -c1-2";
    assert_eq!(preview(line, true, 6), Some((0, "é\nfi\n".into())));
    assert_eq!(preview(line, false, 7), Some((0, "éc\nfi\n".into())));
    assert_eq!(preview(line, false, 6), None);
    let hits = "jutils batch rg -n clair|final log :: head -2 :: cut -c1-4";
    assert_eq!(preview(hits, true, 10), Some((0, "2:é\n3:fi\n".into())));
    assert_eq!(preview(hits, false, 11), Some((0, "2:éc\n3:fi\n".into())));
    assert_eq!(preview(hits, false, 10), None);
    let all = "jutils batch rg -n clair|final log :: cut -c1-4";
    assert_eq!(preview(all, true, 10), Some((0, "2:é\n3:fi\n".into())));
    assert_eq!(preview(all, false, 11), Some((0, "2:éc\n3:fi\n".into())));
    assert_eq!(preview(all, false, 10), None);
    let first = "jutils batch rg -n clair|final log :: cut -c1-3 :: head -n1";
    assert_eq!(preview(first, true, 4), Some((0, b"2:\xc3\n".to_vec())));
    assert_eq!(preview(first, false, 5), Some((0, "2:é\n".into())));
    let mut late_text = b"ok\n".to_vec();
    late_text.resize(132 << 10, b'x');
    late_text.extend_from_slice(b"ok\xff\n");
    fs::write(dir.path().join("bad"), late_text).unwrap();
    let invalid = "jutils batch rg -nF ok bad :: cut -c1-3 :: head -1";
    assert_eq!(preview(invalid, false, 4), None);
    assert_eq!(preview(invalid, true, 4), Some((0, b"1:o\n".to_vec())));
    let index = "jutils batch rg -nF clair log :: cut -c1-1 ::: head -1 log";
    assert_eq!(preview(index, true, 7), Some((0, b"2\nskip\n".to_vec())));
    let mut late = vec![b'x'; 132 << 10];
    late[..4].copy_from_slice(b"ok!\n");
    late.push(0);
    fs::write(dir.path().join("binary"), late).unwrap();
    let binary = "jutils batch rg -nF ok binary :: cut -c1-2 :: head -1";
    assert_eq!(preview(binary, true, 3), None);
    let wide = format!("{}\na\n\nbc", "x".repeat(8191));
    fs::write(dir.path().join("wide"), wide).unwrap();
    for tool in ["head", "tail"] {
        let cmd = format!("jutils batch {tool} -4 wide :: cut -c1-2");
        assert_eq!(preview(&cmd, true, 9), Some((0, b"xx\na\n\nbc\n".to_vec())));
    }
    fs::write(dir.path().join("wide"), format!("{}é", "x".repeat(8191))).unwrap();
    assert_eq!(
        preview("jutils batch head -1 wide :: cut -c1-2", false, 9),
        None
    );
    for stage in [
        "tail -n 02 log :: cut -c1-2",
        "tail -2 log :: cut -c1-2 log",
        "tail -2 log :: cut -c1-0",
        "tail -2 log :: cut -c1-2 ::",
        "tail -2 log :: cut -c1-2 ::: cat missing",
        "rg -n miss log :: head -2 ::: head -1 log",
        "rg -n skip log :: head -0",
        "rg -n skip ././log :: head -1",
        "rg -n skip .//log :: head -1",
        "rg -n skip log :: head -1 :: cut -c1-0",
        "rg -n skip log :: head -1 :: cut -c1-2 ::",
        "rg -n skip log :: cut -c1-2 :: head -1 ::",
        "rg -n skip log :: cut -c1-2 :: head -0",
        "rg -n skip log :: cut -c1-2 log",
        "rg -n skip .//log :: cut -c1-2",
        "rg -n skip ././log :: cut -c1-2 :: head -1",
        "rg -n miss log :: cut -c1-2 ::: head -1 log",
    ] {
        assert_eq!(
            preview(&format!("jutils batch {stage}"), true, 64),
            None,
            "{stage}"
        );
    }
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
    let clipped = run("jutils batch cat a :: head -n 1 ::: grep -nF two a :: tail -1");
    let filtered = [
        "jutils batch basename -a a :: rev",
        "jutils batch cat a :: head -n 0",
        "jutils batch cat a :: tail -+2",
        "jutils batch cat a :: head -1 ::: grep -F zzz a :: tail -1",
        "jutils batch grep :: a :: head -1",
        "jutils batch git status :: wc -l",
        "jutils grep -nF --block two a",
        "jutils wait --tail 1 file a",
    ]
    .map(|line| (line, run(line)));
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(hit, Some((0, b"2:two\none\n".to_vec())));
    assert_eq!(miss, None);
    assert_eq!(clipped, Some((0, b"one\n2:two\n".to_vec())));
    for (line, result) in filtered {
        assert_eq!(result, None, "{line}");
    }
}

#[cfg(test)]
#[test]
fn filters_answer_like_the_programs_behind_a_pipe() {
    use std::process::{Command, Stdio};
    let mut seed = 7u64;
    let mut pick = |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let program = |argv: &[&str], locale: &str, text: &str| {
        let mut tool = Command::new(format!("/usr/bin/{}", argv[0]))
            .args(&argv[1..])
            .env_clear()
            .env("LC_ALL", locale)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // A short text fits into the pipe. The program may end before it reads.
        let _ = io::Write::write_all(&mut tool.stdin.take().unwrap(), text.as_bytes());
        let done = tool.wait_with_output().unwrap();
        (done.status.code().unwrap() as u8, done.stdout)
    };
    let shown = |(code, out): &(u8, Vec<u8>)| (*code, String::from_utf8_lossy(out).into_owned());
    let lines =
        "|foo|foo bar|a:b:c|Foo|\tx|caf\u{e9} foo|\u{e9}|e\u{301}x|\u{1f600}ab|x\r|foo-bar qux";
    let numbers = "  3 b|10 a|3 B|3 a|007|7| 12\t\u{e9}|3 a|0|3 b| 3 b";
    let calls = "cut -c1-3, cut -c 2, cut -c2-, cut -c1-3000, cut -c 2-2, cut -d: -f2, cut -b1-2, \
        tail, tail -1, tail -n 2, tail -n3, tail -n +2, tail -n +1, tail -n +40, tail +2, tail -c 5, \
        tail -c3, tail -c +4, tail -400, sort, sort -r, sort -u, uniq, uniq -c, \
        grep foo, grep -v foo, grep -i FOO, grep -c o, grep -vc o, grep -n a, grep -E foo|b$, \
        grep -vE ^foo|x, grep -nE [a-f]o+, grep -iE FOO|X, grep -A1 bar, grep -n -B1 -A2 b, \
        grep -q foo, grep -l foo, grep -Hn foo, grep -Hc foo, grep -F a:b, grep -Fx foo, \
        grep -h foo, grep foo -, grep -v -e foo -e x, grep ., grep -no o, \
        grep -oE .{0,2}(b|a).?, grep -ohi F.*O";
    // The same with lines that begin with a number.
    let sorts = "sort -n, sort -rn, sort -n -r, sort -nr, uniq -c, sort -u";
    let mut answered = [0; 2];
    for case in 0..300 {
        let numeric = case % 6 == 0;
        let (lines, calls) = if numeric {
            (numbers, sorts)
        } else {
            (lines, calls)
        };
        let lines: Vec<_> = lines.split('|').collect();
        let calls: Vec<_> = calls.split(", ").map(str::trim_start).collect();
        let call = calls[pick(calls.len())];
        let rows: Vec<_> = (0..pick(16)).map(|_| lines[pick(lines.len())]).collect();
        let mut text = rows.join("\n");
        if pick(3) > 0 && !text.is_empty() {
            text.push('\n');
        }
        let argv: Vec<_> = call.split(' ').collect();
        for (c, locale) in [(true, "C"), (false, "en_US.UTF-8")] {
            if let Some(got) = filter(&argv, text.as_bytes(), c) {
                answered[usize::from(c)] += 1;
                let want = program(&argv, locale, &text);
                assert_eq!(shown(&got), shown(&want), "{locale} {call} {text:?}");
            }
        }
    }
    assert!(answered.iter().all(|&n| n > 240), "{answered:?} of 300");
    // What the programs refuse, read in their own way or take from files.
    for call in "tail -0, tail -n 0, tail -n 010, tail -n +0, tail +0, tail -+2, tail -r, tail -f, \
        tail -n 2 x, cut -c1-2,4, cut -c0-1, cut -c3-1, cut -c, grep, grep foo x, grep -r foo, \
        grep -m1 foo, grep -ow foo, grep -f x, grep -Z foo, head -c 3, sort -k2, sort -t: -k2, \
        sort -ru, sort -nu, sort -h, sort x, sort -, uniq -d, uniq x"
        .split(", ")
    {
        let argv: Vec<_> = call.trim_start().split(' ').collect();
        assert_eq!(filter(&argv, b"1 foo\n2 bar\n", false), None, "{call}");
    }
    for text in ["1.5", "-1", "x", "", "1,000", "1a", "1234567890123456789"] {
        assert_eq!(
            filter(&["sort", "-n"], format!("{text}\n2\n").as_bytes(), true),
            None,
            "{text}"
        );
    }
    let long = b"a\n".repeat(4096);
    assert_eq!(filter(&["cut", "-c1"], b"a\xffb\n", false), None);
    assert_eq!(filter(&["sort"], b"a\xffb\n", false), None);
    assert_eq!(filter(&["sort"], "\t\n\u{3c0}\n".as_bytes(), false), None);
    assert_eq!(
        filter(
            &["uniq"],
            "e\u{301}\n\u{e9}\n\u{1f600}\n\u{3c0}\n".as_bytes(),
            false
        ),
        None
    );
    assert_eq!(filter(&["grep", "a"], b"a\0b\n", false), None);
    assert_eq!(filter(&["grep", "-q", "a"], &long, false), None);
    // These leave before the end of a long text, which ends the command before them.
    for flag in ["-m1", "-l"] {
        assert!(filter(&["rg", flag, "a"], &long[..4], false).is_some());
        assert_eq!(filter(&["rg", flag, "a"], &long, false), None, "{flag}");
    }
}

#[cfg(test)]
#[test]
fn ls_answers_like_the_program() {
    let dir = std::env::temp_dir().join(format!("jutils-ls-names-{}", std::process::id()));
    fs::create_dir_all(dir.join("d/sub")).unwrap();
    // An absolute name must not lead to this one.
    fs::create_dir(dir.join("bin")).unwrap();
    for name in [
        "b.x",
        "a.x",
        "B.y",
        "d/z",
        "d/a",
        "\u{e9}t\u{e9}",
        ".h",
        "a-b",
        "ab",
        "a_b",
    ] {
        fs::write(dir.join(name), "").unwrap();
    }
    std::os::unix::fs::symlink("d", dir.join("l")).unwrap();
    std::os::unix::fs::symlink("none", dir.join("dead")).unwrap();
    // Two of them are equally old.
    for (name, age) in [("a.x", 5), ("B.y", 50), ("d", 20), ("b.x", 5), ("d/a", 9)] {
        let time = std::time::SystemTime::now() - std::time::Duration::from_secs(1000 - age);
        let time = time
            .duration_since(std::time::UNIX_EPOCH)
            .map(|t| std::time::UNIX_EPOCH + std::time::Duration::from_secs(t.as_secs()));
        let file = fs::File::open(dir.join(name)).unwrap();
        file.set_modified(time.unwrap()).unwrap();
    }
    let mut wrong = Vec::new();
    for (line, answered) in [
        ("b.x a.x B.y", true),
        ("d/z a.x d/a ./b.x", true),
        ("-d d l b.x d/ . ..", true),
        ("-1d d a.x", true),
        ("-1 b.x a.x", true),
        ("a-b ab a_b B.y b.x \u{e9}t\u{e9} .h", true),
        ("dead a.x", true),
        ("", true),
        ("-1 d", true),
        ("-a", true),
        ("-t d", true),
        ("l a.x", true),
        ("l", true),
        ("d/ l/ ./d .", true),
        ("-a d d/sub", true),
        ("-1A . d", true),
        ("-t a.x B.y d b.x l dead", true),
        ("-dt a.x d B.y d/sub l dead", true),
        ("-1 -t -d b.x a.x", true),
        ("-t d/", true),
        ("-ta d", true),
        ("a.x/", false),
        ("missing a.x", false),
        ("a.x -d", false),
        ("-", false),
        ("-l a.x", false),
        ("-- a.x", true),
        ("/bin", true),
        ("-t /bin d", true),
        (&format!("{0}/d {0}/a.x b.x", dir.display()), true),
    ] {
        let args: Vec<_> = line.split(' ').filter(|word| !word.is_empty()).collect();
        let argv: Vec<_> = std::iter::once("ls").chain(args.iter().copied()).collect();
        for (c, locale) in [(true, "C"), (false, "en_US.UTF-8")] {
            let got = read(&dir, &argv, c, &mut None);
            let want = std::process::Command::new("/bin/ls")
                .args(&args)
                .current_dir(&dir)
                .env_clear()
                .env("LC_ALL", locale)
                .output()
                .unwrap();
            if got.is_some() != answered
                || got.is_some_and(|(code, out)| code != 0 || out != want.stdout)
            {
                wrong.push((line.to_owned(), locale));
            }
        }
    }
    fs::remove_dir_all(&dir).unwrap();
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// The shell can stand in another folder and have other variables than its process.
#[cfg(all(test, target_os = "macos"))]
#[test]
fn git_answers_for_the_folder_and_the_variables_of_the_shell() {
    use std::os::unix::fs::MetadataExt;
    use std::process::Command;
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().canonicalize().unwrap();
    let program = Path::new("/usr/bin/git");
    let real = |args: &[&str]| {
        let done = Command::new(program)
            .args(args)
            .current_dir(&dir)
            .env_clear()
            .env("HOME", &dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(done.status.success(), "{args:?} {done:?}");
        done.stdout
    };
    let own = |cwd: &str, args: &[&str], extra: Option<(&str, &str)>| {
        let home = ("HOME", dir.to_str().unwrap());
        let variables = [home].into_iter().chain(extra);
        let variables = variables.map(|(key, value)| (key.into(), value.into()));
        let (code, answer) = git(&dir.join(cwd), program, variables, args, None)?;
        assert_eq!(code, 0, "{args:?}");
        Some(answer)
    };
    real(&["init", "-q", "one/two"]);
    fs::write(dir.join("one/two/file"), "text\n").unwrap();
    // Older than the index, or Git would write that one again.
    let file = fs::File::options()
        .write(true)
        .open(dir.join("one/two/file"));
    let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1 << 30);
    file.unwrap().set_modified(old).unwrap();
    real(&["-C", "one/two", "add", "file"]);
    let name = ["-c", "user.name=A", "-c", "user.email=a@example.com"];
    let commit = ["-C", "one/two", "commit", "-qm", "first"];
    real(&[&name[..], &commit].concat());
    fs::create_dir(dir.join("one/two/below")).unwrap();
    for path in ["one/two/file", "one/two/below/new"] {
        fs::write(dir.join(path), "another text\n").unwrap();
    }
    let here = std::env::current_dir().unwrap();
    for args in [
        &["log", "--oneline", "-1"][..],
        &["rev-parse", "HEAD"],
        &["show", "HEAD:file"],
        &["status", "--short"],
        &["ls-files"],
        &["ls-files", "-z"],
        &["ls-files", "--", "*.rs"],
        &["diff"],
        &["diff", "--stat", "HEAD"],
    ] {
        let whole = Some(real(&[&["-C", "one/two"], args].concat()));
        assert_eq!(own("one/two", args, None), whole);
        assert_eq!(own("one", &[&["-C", "two"], args].concat(), None), whole);
        for extra in [
            ("GIT_DIR", "x"),
            ("DEVELOPER_DIR", "/x"),
            ("HOME", ""),
            ("GIT_CONFIG_GLOBAL", dir.join("own").to_str().unwrap()),
        ] {
            fs::write(dir.join("own"), "[log]\ndecorate = full\n").unwrap();
            // The last value of a variable is not looked for, a shell has only one.
            let one = if extra.0 == "HOME" {
                git(
                    &dir.join("one/two"),
                    program,
                    [(extra.0.into(), extra.1.into())].into_iter(),
                    args,
                    None,
                )
                .map(|answer| answer.1)
            } else {
                own("one/two", args, Some(extra))
            };
            assert_eq!(one, None, "{extra:?}");
        }
        assert_eq!(own("one", args, None), None);
    }
    // This process stays in its folder, and its variables do not count.
    assert_eq!(std::env::current_dir().unwrap(), here);
    let stat = ["-C", "one/two", "diff", "--stat"];
    let narrow = own("", &stat, Some(("COLUMNS", "1"))).unwrap();
    assert!(narrow.starts_with(b" file | "), "{narrow:?}");
    let ask = |args: &[&str], output| {
        let home = [("HOME".into(), dir.clone().into())].into_iter();
        git(&dir.join("one/two"), program, home, args, output)
    };
    assert_eq!(ask(&["diff", "--quiet"], None), Some((1, Vec::new())));
    // Git would write into the file that it reads.
    let file = fs::metadata(dir.join("one/two/file")).unwrap();
    assert_eq!(ask(&["diff"], Some((file.dev(), file.ino()))), None);
    for (args, known) in [
        ("status --short", true),
        ("-C one --no-pager diff --stat", true),
        ("--no-optional-locks status -s", true),
        ("status", false),
        ("diff", true),
        ("diff HEAD~1 -- src", true),
        ("diff --word-diff", false),
        ("log --oneline -1", false),
        ("log --oneline -Sword -- src", true),
        ("log --oneline -Sword --all", false),
    ] {
        assert_eq!(
            git_state(&args.split(' ').collect::<Vec<_>>()),
            known,
            "{args}"
        );
    }
}

/// The shell can stand in another folder than its process and can send the answer to a file.
#[cfg(all(test, target_os = "macos"))]
#[test]
fn rg_answers_for_the_folder_and_the_output_of_the_shell() {
    use std::os::unix::fs::MetadataExt;
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path().canonicalize().unwrap();
    fs::create_dir_all(dir.join("one/.git")).unwrap();
    fs::create_dir(dir.join("one/b")).unwrap();
    fs::write(dir.join("one/.gitignore"), "skip\n").unwrap();
    for (name, text) in [
        ("skip", "fn skip\n"),
        ("b/skip", "fn skip\n"),
        ("a.rs", "fn a\n"),
        ("b/c.txt", "one\nfn c\n"),
        ("b/out", "fn out\n"),
        ("b/long", &"fn long\n".repeat(1025)),
        ("b/piece", &"fn last\n".repeat(1024)),
    ] {
        fs::write(dir.join("one").join(name), text).unwrap();
    }
    let ask = |cwd: &str, args: &str, output, quiet| {
        let args: Vec<_> = args.split(' ').collect();
        rg(&dir.join(cwd), &args, output, quiet, None)
    };
    let text = |cwd: &str, args: &str| {
        let found = ask(cwd, args, None, true)?;
        assert!(!found.early);
        Some((found.code, String::from_utf8(found.bytes).unwrap()))
    };
    let some = |code: u8, text: &str| Some((code, text.to_owned()));
    assert_eq!(text("one", "fn -g *.rs"), some(0, "a.rs:fn a\n"));
    // Such a rule starts at the folder of the shell, also in an absolute path.
    let one = dir.join("one").to_str().unwrap().to_owned();
    let rows = format!("{one}/b/c.txt:fn c\n");
    assert_eq!(text("one", &format!("fn -g b/c.* {one}")), some(0, &rows));
    assert_eq!(
        text("one/b", "-n fn ../a.rs c.txt"),
        some(0, "../a.rs:1:fn a\nc.txt:2:fn c\n")
    );
    assert_eq!(
        text("one", "-l fn"),
        some(0, "a.rs\nb/c.txt\nb/long\nb/out\nb/piece\n")
    );
    assert_eq!(text("one/b", "-l fn"), some(0, "c.txt\nlong\nout\npiece\n"));
    assert_eq!(
        text("one", "fn skip a.rs -N"),
        some(0, "skip:fn skip\na.rs:fn a\n")
    );
    assert_eq!(text("one", "--files b -g *.txt"), some(0, "b/c.txt\n"));
    assert_eq!(text("one", "absent"), some(1, ""));
    // The file with the answer is not part of the search.
    let out = fs::metadata(dir.join("one/b/out")).unwrap();
    let left = ask("one", "-l fn", Some((out.dev(), out.ino())), true).unwrap();
    assert_eq!(left.bytes, b"a.rs\nb/c.txt\nb/long\nb/piece\n");
    // The code when nobody reads the answer to its end.
    for (args, threads, unread) in [
        ("fn b", true, 0),
        ("fn a.rs b/c.txt", true, 0),
        ("fn a.rs", false, 0),
        ("fn b/long", false, 1),
        ("fn b/piece", false, 0),
        ("-j1 -l fn b", false, 0),
        ("--sort path fn a.rs b/long", false, 0),
        ("--sort path fn b/long a.rs", false, 1),
    ] {
        let found = ask("one", args, None, true).unwrap();
        assert_eq!((found.threads, found.unread), (threads, unread), "{args}");
    }
    // Input to search, private names, large files, errors and unknown options.
    fs::write(dir.join("one/.env"), "fn secret\n").unwrap();
    fs::create_dir(dir.join("one/d")).unwrap();
    fs::write(dir.join("one/d/a.pem"), "fn secret\n").unwrap();
    let huge = "fn huge\n".repeat(1 << 20);
    fs::write(dir.join("one/huge"), &huge).unwrap();
    assert_eq!(text("one", "-l fn huge"), some(0, "huge\n"));
    fs::write(dir.join("one/huge"), huge + "\n").unwrap();
    assert!(ask("one", "fn", None, false).is_none());
    for args in ["fn d", "fn .env", "-l fn huge", "--json fn"] {
        assert!(ask("one", args, None, true).is_none(), "{args}");
    }
    // The shell writes what ripgrep says about a path that is not there.
    let found = ask("one", "fn b/c.txt none", None, true).unwrap();
    assert_eq!((found.code, &*found.bytes), (2, &b"b/c.txt:fn c\n"[..]));
    let said = "rg: none: No such file or directory (os error 2)\n";
    assert_eq!(found.errors, [(0usize, said.as_bytes().to_vec())]);
}

/// ripgrep stops when nobody reads any more, but not before it has seen about so many files.
#[cfg(all(test, target_os = "macos"))]
#[test]
fn a_search_for_a_few_lines_ends_early_in_large_folders() {
    let dir = tempfile::tempdir().unwrap();
    let row = format!("needle {:90}\n", "");
    for i in 0..600 {
        let folder = dir.path().join(if i < 20 { "small" } else { "large" });
        let folder = folder.join((i / 10).to_string());
        fs::create_dir_all(&folder).unwrap();
        let rare = if i % 100 == 0 { "rare\n" } else { "" };
        fs::write(
            folder.join(i.to_string()),
            format!("{rare}{}", row.repeat(8)),
        )
        .unwrap();
    }
    let ask = |args: &str, enough: Option<(usize, usize)>| {
        let args: Vec<_> = args.split(' ').collect();
        let seen = std::sync::Mutex::new((0, 0));
        let full = |piece: &[u8]| {
            let (lines, bytes) = &mut *seen.lock().unwrap();
            *lines += memchr::memchr_iter(b'\n', piece).count();
            *bytes += piece.len();
            enough.is_some_and(|enough| *lines >= enough.0 && *bytes >= enough.1)
        };
        let found = rg(dir.path(), &args, None, true, enough.map(|_| &full as _)).unwrap();
        assert_eq!(found.code, 0);
        (found.early, String::from_utf8(found.bytes).unwrap())
    };
    for (args, enough, early) in [
        ("needle small", (5, 0), false),
        ("needle large", (5, 0), true),
        ("needle large", (5, 100_000), true),
        ("needle large", (5, 1 << 20), false),
        ("needle large", (5000, 0), false),
        ("-l needle large", (5, 0), true),
        ("-l needle large", (5, 1000), true),
        ("-c needle large", (5, 1000), true),
        ("rare large", (3, 0), true),
        ("rare large", (6, 0), false),
        ("--files", (5, 0), false),
        ("--sort path needle large", (5, 0), false),
        ("-j1 needle large", (5, 0), false),
    ] {
        let (_, all) = ask(args, None);
        let (ended, part) = ask(args, Some(enough));
        if early {
            assert!(ended && part.len() < all.len(), "{args} {enough:?}");
            assert!(part.lines().count() >= enough.0, "{args} {enough:?}");
            assert!(part.len() >= enough.1, "{args} {enough:?} {}", part.len());
            let all: std::collections::HashSet<_> = all.lines().collect();
            assert!(part.lines().all(|line| all.contains(line)));
        } else {
            assert!(!ended && part == all, "{args} {enough:?}");
        }
    }
    // It does not have to read the files that it knows of to see that the folder is large.
    let (_, all) = ask("needle large", None);
    let (_, part) = ask("needle large", Some((5, 0)));
    assert!(part.len() < all.len() / 4 * 3, "{}", part.len());
}
