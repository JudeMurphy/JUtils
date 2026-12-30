//! Git reads, ripgrep and filters after `::` for the CLI batch. Exact allowlists only.
//! Unknown options are refused, so no stage can write a file or start another program.
//! One exception, as in plain Git: `git diff` may refresh time stamps in `.git/index`.
use crate::{
    files::{self, Outcome},
    filters::{self, Buffer},
    folders, git_config, named, records, sed, tree,
};
use std::{
    io::{self, Write},
    os::{fd::AsRawFd, unix::process::ExitStatusExt},
    path::Path,
    process::{Child, Command, Stdio},
};

/// Options of one tool. Letters in `valued` take a value, attached or as the next word.
#[derive(Default)]
struct Grammar {
    letters: &'static str,
    valued: &'static str,
    long: &'static [&'static str],
    long_valued: &'static [&'static str],
    digits: bool,
}

#[derive(Default)]
struct Parsed<'a> {
    operands: Vec<&'a str>,
    pattern: bool,
    files: bool,
    formats: Vec<&'a str>,
}

fn parse<'a>(args: &[&'a str], g: &Grammar) -> Option<Parsed<'a>> {
    let mut out = Parsed::default();
    let mut words = args.iter().copied();
    while let Some(word) = words.next() {
        if word == "--" {
            out.operands.extend(words);
            break;
        }
        if let Some(name) = word.strip_prefix("--") {
            if let Some((key, value)) = name.split_once('=') {
                if !g.long_valued.contains(&key) {
                    return None;
                }
                if matches!(key, "format" | "pretty") {
                    out.formats.push(value);
                }
            } else if g.long.contains(&name) {
                out.files |= name == "files";
            } else {
                // These need `=`, a separate word would be read as something else.
                if !g.long_valued.contains(&name)
                    || matches!(
                        name,
                        "format" | "pretty" | "abbrev" | "date" | "decorate" | "unified"
                    )
                {
                    return None;
                }
                // Git takes some values only with `=`. Never skip over what could be an option.
                words.next().filter(|v| !v.starts_with('-'))?;
            }
            continue;
        }
        let Some(flags) = word.strip_prefix('-').filter(|s| !s.is_empty()) else {
            if word == "-" {
                return None;
            }
            out.operands.push(word);
            continue;
        };
        if g.digits && flags.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let mut rest = flags.chars();
        while let Some(c) = rest.next() {
            if g.valued.contains(c) {
                out.pattern |= c == 'e';
                if rest.as_str().is_empty() {
                    words.next().filter(|v| !v.starts_with('-'))?;
                }
                break;
            }
            if !g.letters.contains(c) {
                return None;
            }
        }
    }
    Some(out)
}

const RG: Grammar = Grammar {
    letters: "nNiSsFwxvclLoHIUu",
    valued: "ABCmegtTr",
    long: &[
        "no-heading",
        "heading",
        "hidden",
        "no-ignore",
        "files-with-matches",
        "files-without-match",
        "count",
        "count-matches",
        "fixed-strings",
        "ignore-case",
        "smart-case",
        "case-sensitive",
        "word-regexp",
        "line-regexp",
        "line-number",
        "no-line-number",
        "no-filename",
        "with-filename",
        "only-matching",
        "invert-match",
        "multiline",
        "no-messages",
        "no-config",
        "files",
        "trim",
    ],
    long_valued: &[
        "glob",
        "iglob",
        "type",
        "type-not",
        "max-count",
        "max-depth",
        "max-columns",
        "after-context",
        "before-context",
        "context",
        "sort",
        "color",
    ],
    digits: false,
};
const GREP: Grammar = Grammar {
    letters: "aEFGHhIiLlnqsvwxcob",
    valued: "ABCme",
    long: &[],
    long_valued: &[],
    digits: true,
};

/// A program that only reads its standard input.
fn filter(tool: &str, args: &[&str]) -> Option<Command> {
    let g = match tool {
        "head" | "tail" => Grammar {
            valued: "nc",
            digits: true,
            ..Default::default()
        },
        "cut" => Grammar {
            letters: "ns",
            valued: "bcdf",
            ..Default::default()
        },
        "wc" => Grammar {
            letters: "clwm",
            ..Default::default()
        },
        "sort" => Grammar {
            letters: "bdfginruV",
            valued: "kt",
            ..Default::default()
        },
        // A second name would be an output file, so uniq gets no names at all.
        "uniq" => Grammar {
            letters: "cdui",
            ..Default::default()
        },
        "tr" => Grammar {
            letters: "cCdsu",
            ..Default::default()
        },
        "nl" => Grammar {
            valued: "b",
            ..Default::default()
        },
        "cat" => Grammar {
            letters: "benstuv",
            ..Default::default()
        },
        "rev" => Grammar::default(),
        "grep" => GREP,
        "rg" => RG,
        "sed" => {
            let ["-n", script] = args else { return None };
            for part in script.split(';') {
                let open_end = part
                    .strip_suffix(",$p")
                    .is_some_and(|n| files::number(n).is_some());
                if part != "$p" && !open_end {
                    files::sed_range(part)?;
                }
            }
            let mut cmd = Command::new("/usr/bin/sed");
            cmd.args(args);
            return Some(cmd);
        }
        _ => return None,
    };
    let p = parse(args, &g)?;
    let names = match tool {
        "tr" => 1..=2,
        "grep" | "rg" if p.pattern => 0..=0,
        "grep" | "rg" => 1..=1,
        _ => 0..=0,
    };
    if p.files || !names.contains(&p.operands.len()) {
        return None;
    }
    let mut cmd = match tool {
        "rg" => return ripgrep(args),
        "cat" => Command::new("/bin/cat"),
        _ => Command::new(format!("/usr/bin/{tool}")),
    };
    cmd.args(args).env_remove("GREP_OPTIONS");
    Some(cmd)
}

/// With more work than cores, ripgrep's usual twelve threads cost three times the
/// processor time of four and finish no sooner. A thread option in the call comes later and wins.
pub(crate) fn rg_threads() -> Option<&'static str> {
    let mut load = [0.0];
    // SAFETY: the buffer holds the one value that is asked for.
    let known = unsafe { libc::getloadavg(load.as_mut_ptr(), 1) } == 1;
    let cores = std::thread::available_parallelism().ok()?.get();
    let own = std::env::var_os("RIPGREP_CONFIG_PATH").is_some();
    (known && !own).then(|| few_threads(load[0], cores))?
}

fn few_threads(load: f64, cores: usize) -> Option<&'static str> {
    (cores > 4 && load > cores as f64).then_some("-j4")
}

#[test]
fn ripgrep_gets_few_threads_only_on_a_busy_mac() {
    assert_eq!(few_threads(100.0, 32), Some("-j4"));
    assert_eq!(few_threads(20.0, 32), None);
    assert_eq!(few_threads(100.0, 4), None);
}

fn ripgrep(args: &[&str]) -> Option<Command> {
    // A user config can name a preprocessor.
    if std::env::var_os("RIPGREP_CONFIG_PATH").is_some() {
        return None;
    }
    let mut cmd = Command::new("rg");
    cmd.args(rg_threads());
    cmd.arg("--no-config").args(args);
    Some(cmd)
}

/// The first program of a stage, reading files or a repository.
fn source(tool: &str, args: &[&str]) -> Option<Command> {
    match tool {
        "git" => git(args),
        "rg" => {
            let p = parse(args, &RG)?;
            let skip = usize::from(!p.pattern && !p.files);
            if p.operands.len() < skip
                || p.operands[skip..]
                    .iter()
                    .any(|name| std::fs::metadata(name).is_ok_and(|m| !m.is_file() && !m.is_dir()))
            {
                return None;
            }
            ripgrep(args)
        }
        _ => crate::native_read::command(tool, args),
    }
}

const LOG_LETTERS: &str = "pswbiEFPM";
const DIFF_LONG: &[&str] = &[
    "stat",
    "name-only",
    "name-status",
    "numstat",
    "shortstat",
    "summary",
    "patch",
    "raw",
    "no-color",
    "no-renames",
    "find-renames",
    "relative",
    "minimal",
    "patience",
    "histogram",
    "ignore-all-space",
    "ignore-space-change",
    "ignore-blank-lines",
    "full-index",
    "no-prefix",
    "word-diff",
    // diff only
    "cached",
    "staged",
    "check",
    "exit-code",
    "quiet",
    "merge-base",
];
const LOG_LONG: &[&str] = &[
    "stat",
    "name-only",
    "name-status",
    "numstat",
    "shortstat",
    "summary",
    "patch",
    "no-patch",
    "raw",
    "no-color",
    "no-renames",
    "find-renames",
    "relative",
    "minimal",
    "patience",
    "histogram",
    "ignore-all-space",
    "ignore-space-change",
    "ignore-blank-lines",
    "full-index",
    "no-prefix",
    "word-diff",
    "oneline",
    "all",
    "branches",
    "tags",
    "remotes",
    "first-parent",
    "merges",
    "no-merges",
    "graph",
    "decorate",
    "no-decorate",
    "reverse",
    "abbrev-commit",
    "no-abbrev-commit",
    "follow",
    "left-right",
    "cherry-pick",
    "topo-order",
    "date-order",
    "no-notes",
    "no-walk",
    "regexp-ignore-case",
    "extended-regexp",
    "fixed-strings",
    "invert-grep",
    "pickaxe-all",
    "pickaxe-regex",
];

fn git(mut args: &[&str]) -> Option<Command> {
    // Settings from `git -c` of a caller win over the overrides below.
    if std::env::var_os("GIT_CONFIG_PARAMETERS").is_some() {
        return None;
    }
    let mut dirs = Vec::new();
    while let ["-C", dir, rest @ ..] = args {
        dirs.push(*dir);
        args = rest;
    }
    if let ["--no-pager", rest @ ..] = args {
        args = rest;
    }
    let (&sub, args) = args.split_first()?;
    let (g, fixed): (Grammar, &[&str]) = match sub {
        "status" => (
            Grammar {
                letters: "sbzu",
                long: &[
                    "short",
                    "branch",
                    "porcelain",
                    "long",
                    "untracked-files",
                    "ignored",
                    "no-renames",
                    "show-stash",
                    "ahead-behind",
                    "no-ahead-behind",
                ],
                long_valued: &["porcelain", "untracked-files", "ignored"],
                ..Default::default()
            },
            &["--ignore-submodules=dirty"],
        ),
        "diff" => (
            Grammar {
                letters: "pswbzRM",
                valued: "USG",
                long: DIFF_LONG,
                long_valued: &[
                    "stat",
                    "unified",
                    "diff-filter",
                    "relative",
                    "color",
                    "abbrev",
                    "word-diff",
                    "find-renames",
                    "inter-hunk-context",
                ],
                ..Default::default()
            },
            &[
                "--no-ext-diff",
                "--no-textconv",
                "--ignore-submodules=dirty",
            ],
        ),
        "log" | "show" => (
            Grammar {
                letters: LOG_LETTERS,
                valued: "nUSG",
                long: LOG_LONG,
                long_valued: &[
                    "stat",
                    "unified",
                    "diff-filter",
                    "relative",
                    "color",
                    "abbrev",
                    "word-diff",
                    "find-renames",
                    "inter-hunk-context",
                    "format",
                    "pretty",
                    "date",
                    "decorate",
                    "max-count",
                    "skip",
                    "since",
                    "until",
                    "after",
                    "before",
                    "author",
                    "committer",
                    "grep",
                    "branches",
                    "tags",
                    "remotes",
                ],
                digits: true,
            },
            &["--no-ext-diff", "--no-textconv"],
        ),
        "rev-parse" => (
            Grammar {
                letters: "q",
                long: &[
                    "short",
                    "verify",
                    "quiet",
                    "abbrev-ref",
                    "symbolic-full-name",
                    "show-toplevel",
                    "show-prefix",
                    "show-cdup",
                    "git-dir",
                    "git-common-dir",
                    "absolute-git-dir",
                    "is-inside-work-tree",
                    "is-bare-repository",
                    "is-shallow-repository",
                    "all",
                    "branches",
                    "tags",
                    "remotes",
                ],
                long_valued: &["short", "abbrev-ref"],
                ..Default::default()
            },
            &[],
        ),
        _ => return None,
    };
    let p = parse(args, &g)?;
    if !p.formats.iter().all(|f| plain_format(f)) {
        return None;
    }
    let mut cmd = Command::new("git");
    for dir in &dirs {
        cmd.args(["-C", dir]);
    }
    cmd.args(["--no-pager", "--no-optional-locks", sub])
        .args(fixed)
        .args(args)
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    let filters = if matches!(sub, "status" | "diff") {
        git_config::program_keys("git".as_ref(), &dirs)?
    } else {
        Vec::new()
    };
    git_config::override_config(&mut cmd, &filters)?;
    Some(cmd)
}

/// A name can be an alias from the repository, and %G runs the signature program.
fn plain_format(f: &str) -> bool {
    let builtin = matches!(
        f,
        "oneline" | "short" | "medium" | "full" | "fuller" | "reference" | "raw"
    );
    let custom = f.contains('%') || f.starts_with("format:") || f.starts_with("tformat:");
    let signature = f
        .split('%')
        .skip(1)
        .any(|s| s.trim_start_matches(['-', '+', ' ']).starts_with('G'));
    builtin || custom && !signature
}

/// Split at `::`, except where it is the text a search looks for.
fn split<'a, 'b>(stage: &'b [&'a str]) -> Vec<&'b [&'a str]> {
    let (mut parts, mut start) = (Vec::new(), 0);
    for (i, word) in stage.iter().enumerate() {
        if *word != "::" {
            continue;
        }
        let g = match stage.get(start) {
            Some(&"grep") => Some(&GREP),
            Some(&"rg") => Some(&RG),
            _ => None,
        };
        let is_pattern = g
            .and_then(|g| parse(&stage[start + 1..i], g))
            .is_some_and(|p| p.operands.is_empty() && !p.pattern && !p.files);
        if !is_pattern {
            parts.push(&stage[start..i]);
            start = i + 1;
        }
    }
    parts.push(&stage[start..]);
    parts
}

pub(crate) fn has_filter(stage: &[&str]) -> bool {
    split(stage).len() > 1
}

/// The changed files as Git shows them. This starts no program, so no settings are read for one.
fn state(args: &[&str]) -> Option<Vec<u8>> {
    const QUIET: &str = "--no-optional-locks";
    // The caller cannot say this in a batch, where it is always so.
    (!args.contains(&QUIET))
        .then(|| crate::history::status::read(&[&[QUIET], args].concat(), &mut None))?
}

/// The whole output of the first stage. None starts its program.
fn read(
    tool: &str,
    args: &[&str],
    c: bool,
    known: bool,
    head: Option<usize>,
) -> Option<(u8, Vec<u8>)> {
    if tool == "git" {
        return Some((0, crate::history::answer(args, false)?));
    }
    if !known {
        return None;
    }
    let mut out = Buffer::default();
    let code = match tool {
        "rg" => {
            if let Some(n) = head
                && let Some((&path, query)) = args.split_last()
                && tree::rg_path(path)
                && let Some(status) =
                    records::rg_preview(query, path, records::RgHits::First(n), None, &mut out)
            {
                return Some((status.ok()?, out.0));
            }
            out.0.clear();
            folders::run_with_head(args, true, None, head, &mut out)
        }
        "grep" => named::run(Path::new(""), args, !c, &mut out)
            .or_else(|| files::run(tool, args, c, &mut out)),
        "sed" => sed::or_ranges(files::run(tool, args, c, &mut out), args, c, &mut out),
        _ => files::run(tool, args, c, &mut out)
            .or_else(|| records::batch_text(tool, args, &mut out)),
    }?;
    Some((code.ok()?, out.0))
}

#[cfg(target_os = "macos")]
#[test]
fn small_unnumbered_head_uses_the_smaller_file_reader() {
    let mut log = tempfile::NamedTempFile::new().unwrap();
    log.write_all(b"warning\n").unwrap();
    let path = log.path().to_str().unwrap();
    for query in [&["entry|warning"][..], &["-N", "entry|warning"][..]] {
        let mut out = Vec::new();
        let result = records::rg_preview(query, path, records::RgHits::First(5), None, &mut out);
        assert!(result.is_none() && out.is_empty());
    }
}

/// `head` ends a search of a folder early, which only running programs can do.
fn ends_early(parts: &[&[&str]]) -> bool {
    let (tool, args) = (parts[0][0], &parts[0][1..]);
    let folder = match tool {
        "rg" => !args.last().is_some_and(|path| Path::new(path).is_file()),
        "grep" => tree::recursive(args),
        _ => false,
    };
    // These read everything before they write.
    let mut stream = parts[1..]
        .iter()
        .take_while(|part| !matches!(part[0], "sort" | "tail" | "wc"));
    folder && stream.any(|part| part[0] == "head")
}

/// The answer of a filter to the text before it. None starts its program.
fn pass(tool: &str, args: &[&str], text: &[u8], c: bool) -> Option<(u8, Vec<u8>)> {
    match (tool, args) {
        ("rg", _) => {
            let mut out = Buffer::default();
            let code = folders::run(args, true, Some(text), &mut out)?;
            Some((code.ok()?, out.0))
        }
        // Not among the filters of a shell, where a command that writes too much for these ends early.
        ("cat", []) => Some((0, text.to_vec())),
        ("head", _) => Some((0, filters::head(args, text)?.to_vec())),
        _ => filters::run(&[&[tool], args].concat(), text, c),
    }
}

/// None means the stage is not approved and nothing was started.
pub(crate) fn run(stage: &[&str], c: bool, out: &mut impl Write) -> Outcome {
    let parts = split(stage);
    let last = parts.len() - 1;
    let mut text = match parts[0] {
        ["git", args @ ..] => state(args),
        _ => None,
    };
    let start = usize::from(text.is_some());
    let mut commands = Vec::new();
    for (i, part) in parts.iter().enumerate().skip(start) {
        let (&tool, args) = part.split_first()?;
        let cmd = if i == 0 {
            source(tool, args)
        } else {
            filter(tool, args)
        };
        // Such a stage never starts its program. It runs here or not at all.
        if cmd.is_none() && i == 0 && !matches!(tool, "sort" | "uniq" | "cut" | "sed") {
            return None;
        }
        commands.push((tool, cmd));
    }
    // This process answers as many stages as it can, from the first one on.
    let known = (c || records::verified_utf8_locale()) && !ends_early(&parts);
    if known
        && let [source, filter] = parts.as_slice()
        && let Some(bytes) = filters::preview(source, filter, c)
    {
        return Some(out.write_all(&bytes).map(|()| 0));
    }
    if known
        && let [["rg", query @ .., path], ..] = parts.as_slice()
        && tree::rg_path(path)
        && let Some(stages) = stage.get(parts[0].len() + 1..)
    {
        let mut buf = Buffer::default();
        if let Some(code) = filters::rg_filtered(query, path, stages, c, &mut buf) {
            if code != 0 {
                eprintln!("jutils: rg before :: returned {code}");
            }
            return Some(out.write_all(&buf.0).map(|()| code));
        }
    }
    let head = match parts.as_slice() {
        [["rg", ..], ["head", args @ ..], ..] => filters::head_count(args),
        _ => None,
    };
    let mut notes = String::new();
    let mut code = 0;
    let mut done = start;
    for part in &parts[start..] {
        let (tool, args) = (part[0], &part[1..]);
        let answer = match &text {
            None => read(tool, args, c, known, head),
            Some(text) if known => pass(tool, args, text, c),
            Some(_) => None,
        };
        let Some((n, answer)) = answer else { break };
        if n != 0 {
            code = n;
            if done < last {
                notes += &format!("jutils: {tool} before :: returned {n}\n");
            }
        }
        text = Some(answer);
        done += 1;
    }
    commands.drain(..done - start);
    if commands.is_empty() {
        eprint!("{notes}");
        return Some(out.write_all(&text?).map(|()| code));
    }
    let commands: Vec<_> = commands
        .into_iter()
        .map(|(tool, cmd)| Some((tool, cmd?)))
        .collect::<Option<_>>()?;
    // Missing programs are reported before anything runs.
    let path = std::env::var_os("PATH").unwrap_or_default();
    for (_, cmd) in &commands {
        let name = Path::new(cmd.get_program());
        if !name.is_absolute() && !std::env::split_paths(&path).any(|d| d.join(name).is_file()) {
            return None;
        }
    }
    eprint!("{notes}");
    Some(
        out.flush()
            .and_then(|()| connect(commands, text))
            .map(|n| if n == 0 { code } else { n }),
    )
}

/// `answer` is the text for the first program.
fn connect(commands: Vec<(&str, Command)>, answer: Option<Vec<u8>>) -> io::Result<u8> {
    let last = commands.len() - 1;
    let mut children: Vec<(&str, Child)> = Vec::new();
    let mut input = match answer {
        Some(_) => Stdio::piped(),
        None => Stdio::null(),
    };
    for (i, (tool, mut cmd)) in commands.into_iter().enumerate() {
        cmd.stdin(std::mem::replace(&mut input, Stdio::null()));
        if i < last {
            cmd.stdout(Stdio::piped());
        }
        match cmd.spawn() {
            Ok(mut child) => {
                if let Some(pipe) = child.stdout.take() {
                    input = pipe.into();
                }
                children.push((tool, child));
            }
            Err(e) => {
                for (_, child) in &mut children {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                return Err(e);
            }
        }
    }
    if let Some(text) = answer
        && let Some(mut pipe) = children[0].1.stdin.take()
    {
        // SAFETY: the pipe is open. A filter that stops early must not end this program.
        unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETNOSIGPIPE, 1) };
        // The filter itself reports what is wrong with it.
        let _ = pipe.write_all(&text);
    }
    let mut code = 0;
    for (i, (tool, child)) in children.iter_mut().enumerate() {
        let status = child.wait()?;
        // A filter such as head may stop reading early.
        if i < last && status.signal() == Some(libc::SIGPIPE) {
            continue;
        }
        let n = status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(1)) as u8;
        if n != 0 {
            code = n;
            if i < last {
                eprintln!("jutils: {tool} before :: returned {n}");
            }
        }
    }
    Ok(code)
}
