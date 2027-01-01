//! Git reads, ripgrep and filters after `::` for the CLI batch. Exact allowlists only.
//! Unknown options are refused, so no stage can write a file or start another program.
//! One exception, as in plain Git: `git diff` may refresh time stamps in `.git/index`.
use crate::{
    files::{self, Outcome},
    filters::{self, Buffer},
    folders, git_config, named, native_read, records, sed, tree,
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

/// An error is the word that is not approved.
fn parse<'a>(args: &[&'a str], g: &Grammar) -> Result<Parsed<'a>, &'a str> {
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
                    return Err(word);
                }
                if matches!(key, "format" | "pretty") {
                    out.formats.push(value);
                }
                out.pattern |= key == "regexp";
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
                    return Err(word);
                }
                out.pattern |= name == "regexp";
                // Git takes some values only with `=`. Never skip over what could be an option.
                words.next().filter(|v| !v.starts_with('-')).ok_or(word)?;
            }
            continue;
        }
        let Some(flags) = word.strip_prefix('-').filter(|s| !s.is_empty()) else {
            if word == "-" {
                return Err(word);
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
                    words.next().filter(|v| !v.starts_with('-')).ok_or(word)?;
                }
                break;
            }
            if !g.letters.contains(c) {
                return Err(word);
            }
        }
    }
    Ok(out)
}

const RG: Grammar = Grammar {
    letters: "nNiSsFwxvclLoHIUuaPq0",
    valued: "ABCmegtTrdjM",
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
        "column",
        "vimgrep",
        "json",
        "null",
        "text",
        "quiet",
        "pcre2",
        "follow",
        "no-ignore-vcs",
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
        "sortr",
        "color",
        "regexp",
        "replace",
        "threads",
        "type-add",
        "max-filesize",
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

/// What a tool reads and prints. Options that write, or start a program, are in none of these.
fn grammar(tool: &str) -> Option<Grammar> {
    Some(match tool {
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
        "awk" => Grammar {
            valued: "Fv",
            ..Default::default()
        },
        "diff" => Grammar {
            letters: "aBbdeinpqTtuwy",
            valued: "CFILUW",
            long: &["brief", "text", "ignore-case", "ignore-all-space"],
            ..Default::default()
        },
        "rev" => Grammar::default(),
        "grep" => GREP,
        "rg" => RG,
        _ => return None,
    })
}

/// A program that only reads its standard input, or the word that is not approved.
fn filter<'a>(tool: &'a str, args: &[&'a str]) -> Result<Command, &'a str> {
    if tool == "sed" {
        let words = native_read::script(args)?;
        return match args.get(words) {
            Some(name) => Err(name),
            None => Ok(native(tool, args)),
        };
    }
    let g = grammar(tool).filter(|_| tool != "diff").ok_or(tool)?;
    let p = parse(args, &g)?;
    let names = match tool {
        "tr" => 1..=2,
        "grep" | "rg" if p.pattern => 0..=0,
        "grep" | "rg" | "awk" => 1..=1,
        // A second name of uniq would be an output file, so it gets no names at all.
        _ => 0..=0,
    };
    if p.files {
        return Err("--files");
    }
    if !names.contains(&p.operands.len()) {
        return Err(p.operands.get(*names.end()).copied().unwrap_or_default());
    }
    match tool {
        "rg" => ripgrep(args),
        "awk" => awk(p.operands[0], args),
        _ => Ok(native(tool, args)),
    }
}

fn native(tool: &str, args: &[&str]) -> Command {
    let dir = if tool == "cat" { "/bin" } else { "/usr/bin" };
    let mut cmd = Command::new(format!("{dir}/{tool}"));
    cmd.args(args).env_remove("GREP_OPTIONS");
    cmd
}

/// With `-safe` awk itself refuses `system`, pipes and every output file before it runs. It would
/// also hide the environment without a word, and `getline` could wait for a terminal.
fn awk<'a>(program: &str, args: &[&'a str]) -> Result<Command, &'a str> {
    for word in AWK_REFUSED {
        if program.contains(word) {
            return Err(word);
        }
    }
    let mut cmd = native("awk", &["-safe"]);
    cmd.args(args);
    Ok(cmd)
}
const AWK_REFUSED: [&str; 2] = ["getline", "ENVIRON"];

/// Tools without a place in `native_read`, with the names of their files.
fn reader<'a>(tool: &'a str, args: &[&'a str]) -> Result<Command, &'a str> {
    let p = parse(args, &grammar(tool).ok_or(tool)?)?;
    let mut names = &p.operands[..];
    if tool == "awk" {
        names = names.get(1..).unwrap_or_default();
        // It would be a variable, and with `-safe` it is a file.
        if let Some(name) = names.iter().find(|name| name.contains('=')) {
            return Err(name);
        }
    }
    let most = match tool {
        // The second name of uniq is an output file.
        "uniq" | "nl" => 1,
        "diff" => 2,
        _ => usize::MAX,
    };
    if names.is_empty() || tool == "diff" && names.len() < 2 {
        return Err("");
    }
    if let Some(name) = names
        .get(most)
        .copied()
        .or(native_read::special(names, true))
    {
        return Err(name);
    }
    // All files of two folders are another question, also because of private ones.
    if tool == "diff"
        && let Some(name) = names.iter().find(|name| Path::new(name).is_dir())
    {
        return Err(name);
    }
    if tool == "awk" {
        return awk(p.operands[0], args);
    }
    Ok(native(tool, args))
}

fn ripgrep<'a>(args: &[&str]) -> Result<Command, &'a str> {
    // A user config can name a preprocessor.
    if std::env::var_os(RG_CONFIG).is_some() {
        return Err(RG_CONFIG);
    }
    let mut cmd = folders::ripgrep().ok_or(NO_RG)?;
    cmd.args(folders::rg_threads());
    cmd.arg("--no-config").args(args);
    Ok(cmd)
}
const RG_CONFIG: &str = "RIPGREP_CONFIG_PATH";
const NO_RG: &str = "ripgrep";

/// The first program of a stage, reading files or a repository, or the word that is not approved.
fn source<'a>(tool: &'a str, args: &[&'a str]) -> Result<Command, &'a str> {
    match tool {
        "git" => git(args),
        "rg" => {
            let p = parse(args, &RG)?;
            let skip = usize::from(!p.pattern && !p.files);
            let names = p.operands.get(skip..).ok_or("")?;
            match native_read::special(names, true) {
                Some(name) => Err(name),
                None => ripgrep(args),
            }
        }
        "sort" | "cut" | "nl" | "rev" | "uniq" | "awk" | "diff" => reader(tool, args),
        _ => native_read::command(tool, args),
    }
}

/// `grep --block` is a form of its own, which no program knows.
fn blocks(tool: &str, args: &[&str]) -> bool {
    let mut options = args.iter().take_while(|word| **word != "--");
    tool == "grep" && options.any(|word| *word == "--block")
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

/// A Git read that is approved here.
struct Read<'a, 'b> {
    folders: Vec<&'a str>,
    command: &'a str,
    /// The options that it always gets here, and those of the caller.
    fixed: &'static [&'static str],
    args: &'b [&'a str],
}

fn approved<'a, 'b>(mut args: &'b [&'a str]) -> Result<Read<'a, 'b>, &'a str> {
    // Settings from `git -c` of a caller win over the overrides below.
    if std::env::var_os(GIT_CONFIG).is_some() {
        return Err(GIT_CONFIG);
    }
    let mut dirs = Vec::new();
    while let ["-C", dir, rest @ ..] = args {
        dirs.push(*dir);
        args = rest;
    }
    if let ["--no-pager", rest @ ..] = args {
        args = rest;
    }
    let (&sub, args) = args.split_first().ok_or("")?;
    let (g, fixed): (Grammar, &'static [&'static str]) = match sub {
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
        // Not `-O`, which starts a pager, `-f` and `--textconv`.
        "grep" => (
            Grammar {
                letters: "aiIwvhHEGPFnlLocqpWz",
                valued: "eABCm",
                long: &[
                    "cached",
                    "untracked",
                    "heading",
                    "break",
                    "count",
                    "name-only",
                    "files-with-matches",
                    "files-without-match",
                    "ignore-case",
                    "word-regexp",
                    "invert-match",
                    "line-number",
                    "column",
                    "only-matching",
                    "extended-regexp",
                    "fixed-strings",
                    "perl-regexp",
                    "show-function",
                    "function-context",
                    "full-name",
                    "no-color",
                    "all-match",
                    "and",
                    "or",
                    "not",
                ],
                long_valued: &[
                    "max-depth",
                    "max-count",
                    "after-context",
                    "before-context",
                    "context",
                ],
                digits: true,
            },
            &[],
        ),
        _ => return Err(sub),
    };
    let p = parse(args, &g)?;
    if let Some(format) = p.formats.iter().find(|f| !plain_format(f)) {
        return Err(format);
    }
    Ok(Read {
        folders: dirs,
        command: sub,
        fixed,
        args,
    })
}
const GIT_CONFIG: &str = "GIT_CONFIG_PARAMETERS";

fn git<'a>(args: &[&'a str]) -> Result<Command, &'a str> {
    let read = approved(args)?;
    let (dirs, sub) = (read.folders, read.command);
    let mut cmd = Command::new("git");
    for dir in &dirs {
        cmd.args(["-C", dir]);
    }
    cmd.args(["--no-pager", "--no-optional-locks", sub])
        .args(read.fixed)
        .args(read.args)
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0");
    let filters = if matches!(sub, "status" | "diff") {
        git_config::program_keys("git".as_ref(), &dirs).ok_or(GIT_SETTINGS)?
    } else {
        Vec::new()
    };
    git_config::override_config(&mut cmd, &filters).ok_or(GIT_SETTINGS)?;
    Ok(cmd)
}
const GIT_SETTINGS: &str = "git config";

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
            .and_then(|g| parse(&stage[start + 1..i], g).ok())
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
fn state(args: &[&str]) -> Option<(u8, Vec<u8>)> {
    use crate::history::{difference, grep, status};
    match approved(args).ok()?.command {
        "diff" => difference::read(args, &mut None).filter(|(code, _)| *code == 0),
        "grep" => grep::read(args, None),
        // In a batch it is always so.
        _ => Some((
            0,
            status::read(&[&["--no-optional-locks"], args].concat(), &mut None)?,
        )),
    }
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
    if blocks(tool, args) {
        let mut out = Buffer::default();
        let code = jcore::block::run(args, &mut out).unwrap_or_else(|e| {
            eprintln!("jutils grep --block: {e}");
            2
        });
        return Some((code, out.0));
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
        // Not among the filters of a shell, where a command that writes too much for these ends early.
        ("cat", []) => Some((0, text.to_vec())),
        ("head", _) => Some((0, filters::head(args, text)?.to_vec())),
        _ => filters::run(&[&[tool], args].concat(), text, c),
    }
}

/// Why a stage was left out, with the word that is the reason and what to write instead.
pub(crate) fn refusal(stage: &[&str]) -> String {
    let parts = split(stage);
    for (i, part) in parts.iter().enumerate() {
        let Some((&tool, args)) = part.split_first() else {
            return "a command is missing beside ::".into();
        };
        let word = match i {
            0 if blocks(tool, args) => continue,
            0 => source(tool, args).err(),
            _ => filter(tool, args).err(),
        };
        if let Some(word) = word {
            return why(tool, word, i > 0);
        }
    }
    "this text or file is not one it can read, run this command separately".into()
}

fn why(tool: &str, word: &str, filter: bool) -> String {
    const ALONE: &str = "run this command separately";
    let option = word.len() > 1 && word.starts_with('-');
    let hint = match (tool, word) {
        (_, NO_RG) => return "ripgrep is not installed, leave out its rarer options".into(),
        (_, "") if filter => return "a pattern or script is missing".into(),
        ("git", "") => return "a command such as status or diff is missing".into(),
        (_, "") => {
            return "a pattern or a file name is missing, a batch reads no standard input".into();
        }
        (_, RG_CONFIG | GIT_CONFIG) => "it can name a program, unset it",
        (_, GIT_SETTINGS) => "it cannot be read",
        (_, "-") => "a batch reads no standard input, name the file",
        _ if word == tool && tool.contains('/') => {
            let name = tool.rsplit('/').next().unwrap_or_default();
            return format!("{tool}, write {name} without its folder");
        }
        _ if word == tool && filter => {
            "here work head, tail, cut, wc, sort, uniq, tr, nl, cat, rev, awk, sed, grep and rg"
        }
        _ if word == tool => "this form is not one of its reads, run this command separately",
        _ if !option && native_read::special(&[word], true).is_some() => {
            "it is neither a file nor a folder"
        }
        ("sed", _) if !option && (!filter || native_read::script(&["-n", word]).is_err()) => {
            "only addresses with p, d, q or = work here, such as /A/,/B/p"
        }
        ("awk", "ENVIRON") => "pass the value with -v NAME=VALUE",
        ("awk", "getline") => "name the files after the program",
        ("git", _) if !option && !word.contains('%') => {
            "only status, diff, log, show, rev-parse and grep work here"
        }
        _ if !option && filter => "a filter reads the text before ::, name no file",
        ("uniq", _) if !option => {
            "a second name is an output file, redirect the output of a separate command"
        }
        ("diff", _) if !option => "only two files work here, run this command separately",
        ("rg", _) if !word.starts_with("--") && word.contains('E') => {
            "-E of rg names an encoding, leave it out: rg knows such patterns anyway"
        }
        ("rg" | "grep", _) if !word.starts_with("--") && word.contains('f') => {
            "write each pattern with -e"
        }
        ("awk", "-f") => "write the program as an argument",
        ("sed", _) if word.starts_with("-i") => "a batch writes no file, use jutils edit",
        ("sort", _) if word.contains('o') => {
            "a batch writes no file, redirect the output of a separate command"
        }
        ("tail", "-f" | "-F") => "use jutils wait --tail N text FILE TEXT",
        ("find", "-delete" | "-exec" | "-execdir" | "-ok" | "-okdir") => {
            "a batch only reads: list the names with -print, then run this command separately"
        }
        _ => ALONE,
    };
    // A whole script would hide the hint.
    let mut short: String = word.chars().take(60).collect();
    if short.len() < word.len() {
        short.push('…');
    }
    let after = if filter { " after ::" } else { "" };
    format!("{}{after}, {hint}", short.replace('\n', " "))
}

/// None means the stage is not approved and nothing was started.
pub(crate) fn run(stage: &[&str], c: bool, out: &mut impl Write) -> Outcome {
    let parts = split(stage);
    let last = parts.len() - 1;
    let (mut notes, mut code, mut text) = (String::new(), 0, None);
    if let ["git", args @ ..] = parts[0]
        && let Some((n, answer)) = state(args)
    {
        code = n;
        if n != 0 && last > 0 {
            notes = format!("jutils: git before :: returned {n}\n");
        }
        text = Some(answer);
    }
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
        let own = blocks(tool, args) || matches!(tool, "sort" | "uniq" | "cut" | "sed");
        if let (Err(word), 0) = (&cmd, i)
            && !own
            && *word != NO_RG
        {
            return None;
        }
        commands.push((tool, cmd.ok()));
    }
    // This process answers as many stages as it can, from the first one on.
    let early = ends_early(&parts) && commands.first().is_some_and(|(_, cmd)| cmd.is_some());
    let known = (c || records::verified_utf8_locale()) && !early;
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
