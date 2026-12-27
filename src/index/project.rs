//! Physical reads. Tracked generated files obey the same ignore rules as untracked
//! ones. For rules that `ignored` leaves open, Git's own parser reads them against an
//! empty private index.
#[path = "ignored.rs"]
mod ignored;
use super::*;
use serde_json::json;
use std::{process::Command, thread};

const MAX_FILE: u64 = 2 << 20;
// /usr/bin/git only looks up one of these, which takes longer than the listing.
const GITS: [&str; 2] = [
    "/Library/Developer/CommandLineTools/usr/bin/git",
    "/Applications/Xcode.app/Contents/Developer/usr/bin/git",
];
pub(crate) use crate::files::privacy::private;
/// Folder names that are never read.
fn left_out() -> Vec<&'static str> {
    EXCLUDED
        .iter()
        .copied()
        .chain([
            "build",
            "derivedData",
            "DerivedData",
            "Pods",
            ".gradle",
            "coverage",
            "vendor",
            "out",
            ".cache",
            ".turbo",
            ".swiftpm",
        ])
        .collect()
}

/// The files below `root`, seen from the folder `base`.
fn listed(base: &str, root: &str) -> io::Result<Vec<u8>> {
    let scratch = tempfile::tempdir()?;
    for d in ["objects", "refs"] {
        std::fs::create_dir(scratch.path().join(d))?;
    }
    std::fs::write(scratch.path().join("HEAD"), "ref: refs/heads/main\n")?;
    let program = GITS.into_iter().find(|p| Path::new(p).is_file());
    let mut git = Command::new(program.unwrap_or("/usr/bin/git"));
    git.env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["--no-optional-locks", "--literal-pathspecs", "--git-dir"])
        .arg(scratch.path())
        .args([
            "--work-tree",
            ".",
            "ls-files",
            "--others",
            "-z",
            "--exclude-per-directory=.gitignore",
        ]);
    for d in left_out() {
        git.arg(format!("--exclude={d}/"));
    }
    crate::session_git::exclude_private(&mut git);
    let output = git.current_dir(base).arg("--").arg(root).output()?;
    if !output.status.success() || !output.stderr.is_empty() {
        return Err(io::Error::other("cannot enumerate project files"));
    }
    Ok(output.stdout)
}

/// A repository below the current folder is listed from its own top. Seen from
/// outside, Git names it as a single entry and nothing in it.
pub(crate) fn split(root: &str) -> (&str, &str) {
    let ends = root.match_indices('/').map(|(i, _)| i).chain([root.len()]);
    ends.filter(|&i| {
        Path::new(&root[..i])
            .join(".git")
            .symlink_metadata()
            .is_ok()
    })
    .last()
    .filter(|_| root != ".")
    .map_or((".", root), |i| {
        (&root[..i], root.get(i + 1..).unwrap_or("."))
    })
}

struct Listing {
    paths: Vec<PathBuf>,
    /// Left out without a rule of the project: what and why.
    skipped: Vec<(String, &'static str)>,
}

fn paths(root: &str, source: bool) -> io::Result<Listing> {
    validate_root(root)?;
    open(Path::new(root), true)?;
    let explicit = root.split('/').any(|p| EXCLUDED.contains(&p));
    let (base, below) = if explicit { (root, ".") } else { split(root) };
    let (names, cut) = match ignored::files(base, below, &left_out()) {
        Some(got) => got,
        // shortcut: Git does not say which folders `left_out` took, count them when asked for.
        None => (
            listed(base, below)?
                .split(|&b| b == 0)
                .filter(|s| !s.is_empty())
                .filter(|s| {
                    !s.split(|&b| b == b'/')
                        .any(crate::files::privacy::component)
                })
                .map(|raw| std::str::from_utf8(raw).map(str::to_owned))
                .collect::<Result<_, _>>()
                .map_err(|_| io::Error::other("non-UTF8 project path"))?,
            Vec::new(),
        ),
    };
    let mut paths = Vec::new();
    let full = |p: &str| match base {
        "." => PathBuf::from(p),
        _ => Path::new(base).join(p),
    };
    let mut skipped: Vec<_> = cut
        .iter()
        .filter(|p| !private(p))
        .map(|p| (format!("{}/", full(p).display()), "tool folder"))
        .collect();
    for p in &names {
        if p.ends_with('/') {
            skipped.push((full(p).display().to_string(), "inner repository"));
            continue;
        }
        if p.contains(".min.") || p.ends_with(".map") || p.ends_with(".bundle.js") {
            skipped.push((full(p).display().to_string(), "built"));
            continue;
        }
        let ext = p.rsplit('.').next().unwrap_or("");
        if source
            && !(symbols::supported(p)
                || matches!(
                    ext,
                    "vue"
                        | "swift"
                        | "kt"
                        | "kts"
                        | "java"
                        | "m"
                        | "mm"
                        | "h"
                        | "cpp"
                        | "c"
                        | "go"
                        | "rb"
                        | "svelte"
                        | "sh"
                        | "cs"
                        | "html"
                ))
        {
            continue;
        }
        paths.push(full(p));
    }
    if paths.is_empty() {
        // Nothing read must not look like nothing found.
        let kind = if source { "source files" } else { "files" };
        let mut why = format!("no {kind} to read in {root}: empty, ignored by Git or left out");
        for (path, reason) in skipped.iter().take(20) {
            why += &format!(", {path} ({reason})");
        }
        return Err(io::Error::other(why));
    }
    paths.sort_unstable_by(|a, b| a.as_os_str().cmp(b.as_os_str()));
    Ok(Listing { paths, skipped })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guarded_reads_recheck_ancestors_and_the_final_entry() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let parent = root.join("folder");
        let old = root.join("old");
        let file = parent.join("x");
        std::fs::create_dir(&parent).unwrap();
        std::fs::write(&file, "first").unwrap();
        let mut data = Vec::new();
        assert_eq!(read(&file, &mut data).unwrap(), None);
        assert_eq!(data, b"first");
        std::fs::rename(&parent, &old).unwrap();
        std::fs::write(old.join("x"), "changed").unwrap();
        symlink(&old, &parent).unwrap();
        data.clear();
        assert!(read(&file, &mut data).is_err());
        assert!(data.is_empty());
        std::fs::remove_file(&parent).unwrap();
        std::fs::create_dir(&parent).unwrap();
        symlink(old.join("x"), &file).unwrap();
        assert_eq!(read(&file, &mut data).unwrap(), Some("link"));
        assert!(data.is_empty());
        assert_eq!(read(&parent, &mut data).unwrap(), Some("special"));
    }

    #[test]
    fn private_directories_pruned_in_both_listings() {
        let dir = tempfile::tempdir().unwrap();
        let physical = dir.path().canonicalize().unwrap();
        let base = physical.to_str().unwrap();
        for folder in ["KeYs", "user.PEM", ".Env.local", "keys2"] {
            let path = dir.path().join("src").join(folder);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("a"), "test").unwrap();
        }
        std::fs::write(dir.path().join(".gitignore"), "!src/KeYs/\n").unwrap();
        let want = ["src/keys2/a"];
        assert_eq!(ignored::files(base, "src", &left_out()).unwrap().0, want);
        std::fs::write(dir.path().join(".gitignore"), "a\\ b\n!src/KeYs/\n").unwrap();
        assert!(ignored::files(base, "src", &left_out()).is_none());
        use std::os::unix::fs::PermissionsExt;
        let private = dir.path().join("src/KeYs");
        let saved = private.metadata().unwrap().permissions();
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0)).unwrap();
        let result = listed(base, "src");
        std::fs::set_permissions(&private, saved).unwrap();
        assert_eq!(result.unwrap(), b"src/keys2/a\0");
    }

    #[test]
    fn ignore_rules_mean_the_same_as_in_git() {
        // JUTILS_CASES=2000 for the long comparison.
        let cases: usize = std::env::var("JUTILS_CASES").map_or(12, |v| v.parse().unwrap());
        let mut seed = std::env::var("JUTILS_SEED").map_or(3u64, |v| v.parse().unwrap());
        let mut pick = |n: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        const NAMES: &[&str] = &[
            "a",
            "b",
            "lib",
            "x.log",
            "y.py",
            "z.pyc",
            ".env",
            "out",
            "build",
            "A",
            "a b",
            "node18",
            "keep.log",
            ".hidden",
            "caf\u{e9}",
            "a.b.c",
        ];
        const RULES: &[&str] = &[
            "a",
            "b/",
            "/lib",
            "*.log",
            "!keep.log",
            "*.py[cod]",
            "lib/*",
            "!lib/a",
            "/a/b",
            "a/b/",
            "node[0-9]*",
            ".*",
            "# note",
            "",
            "**/lib",
            "a/*.py",
            "x.*",
            "b ",
            "!b/",
            "*",
            "!/a",
            "*/",
            "?",
            "a?b",
            "lib/a/",
            "!*.py",
            "a/**",
            "a\\b",
            "[!a]",
            "*b*",
            "/*.log",
            "caf\u{e9}\r",
        ];
        let mut own = 0;
        for case in 0..cases {
            let dir = tempfile::tempdir().unwrap();
            let mut folders = vec![dir.path().to_path_buf()];
            for _ in 0..pick(9) {
                let folder = folders[pick(folders.len())].join(NAMES[pick(NAMES.len())]);
                // A second name in another case would not be the real one.
                if std::fs::create_dir(&folder).is_ok() {
                    folders.push(folder);
                }
            }
            folders.retain(|folder| folder.is_dir());
            for _ in 0..20 {
                let path = folders[pick(folders.len())].join(NAMES[pick(NAMES.len())]);
                if !path.exists() && pick(9) == 0 {
                    let _ = std::os::unix::fs::symlink("a", path);
                } else if !path.is_dir() {
                    let _ = std::fs::write(path, "");
                }
            }
            for folder in &folders {
                if pick(3) == 0 {
                    let text: Vec<_> = (0..1 + pick(4)).map(|_| RULES[pick(RULES.len())]).collect();
                    std::fs::write(folder.join(".gitignore"), text.join("\n")).unwrap();
                }
            }
            if pick(20) == 0 {
                let _ = std::fs::create_dir(folders[pick(folders.len())].join(".git"));
            }
            let physical = dir.path().canonicalize().unwrap();
            let base = physical.to_str().unwrap();
            let root = folders[pick(folders.len())]
                .strip_prefix(dir.path())
                .unwrap();
            let root = root.to_str().filter(|r| !r.is_empty()).unwrap_or(".");
            let Some((mut got, _)) = ignored::files(base, root, &left_out()) else {
                continue;
            };
            own += 1;
            got.sort();
            let raw = String::from_utf8(listed(base, root).unwrap()).unwrap();
            let mut want: Vec<_> = raw.split_terminator('\0').collect();
            want.sort();
            assert_eq!(
                got,
                want,
                "case {case} root {root} in {}",
                dir.keep().display()
            );
        }
        assert!(own * 4 > cases, "{own} of {cases}");
    }
}
fn read(p: &Path, data: &mut Vec<u8>) -> io::Result<Option<&'static str>> {
    let mut file = match open(p, false) {
        Ok(f) => f,
        Err(e) => {
            if p.is_symlink() {
                return Ok(Some("link"));
            }
            return Err(e.into());
        }
    };
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Ok(Some("special"));
    }
    if meta.len() > MAX_FILE {
        return Ok(Some("size"));
    }
    // The known size saves the extra reads that look for the end.
    data.resize(meta.len() as usize, 0);
    let mut end = 0;
    while end < data.len() {
        match file.read(&mut data[end..]) {
            Ok(0) => break,
            Ok(n) => end += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
            Err(e) => return Err(e),
        }
    }
    data.truncate(end);
    if memchr(0, data).is_some() {
        return Ok(Some("binary"));
    }
    // Only a leading comment can declare a generated file.
    for raw in data[..data.len().min(512)].split(|&b| b == b'\n') {
        let line = raw.trim_ascii();
        if line.is_empty() {
            continue;
        }
        let Some(comment) = [b"//".as_slice(), b"#", b"/*", b"*", b"<!--"]
            .iter()
            .find_map(|prefix| line.strip_prefix(*prefix))
        else {
            break;
        };
        let text = comment.trim_ascii_start();
        if [
            b"@generated".as_slice(),
            b"Code generated ",
            b"automatically generated by ",
            b"AUTO-GENERATED",
            b"This file was automatically generated by ",
            b"This file is automatically generated by ",
        ]
        .iter()
        .any(|prefix| text.starts_with(prefix))
        {
            return Ok(Some("generated"));
        }
    }
    Ok(None)
}
// One hand-over per file wakes a thread for every small read.
const GROUP: usize = 16;

fn many_readers(files: usize) -> usize {
    if files >= 1024 { 6 } else { 3 }
}

#[test]
fn large_literal_search_shares_work_without_growing_the_queue() {
    assert_eq!(many_readers(300), 3);
    assert_eq!(many_readers(4378), 6);
    assert!(many_readers(4378) * GROUP <= 96);
}

// Bound the open descriptors and raw input independently of repository size.
// Smaller groups spread slow reads across the workers without increasing queued input.
fn scan<T: Send>(
    paths: &[PathBuf],
    readers: usize,
    visit: impl Fn(&Path, &[u8]) -> io::Result<T> + Sync,
    mut emit: impl FnMut(&Path, Result<T, &'static str>) -> io::Result<()>,
) -> io::Result<()> {
    let count = if paths.len() < 64 {
        1
    } else {
        thread::available_parallelism()
            .map_or(1, usize::from)
            .min(readers)
    };
    thread::scope(|scope| {
        let mut receivers = Vec::new();
        for i in 0..count {
            let (tx, rx) = std::sync::mpsc::sync_channel(4);
            receivers.push(rx);
            let visit = &visit;
            thread::Builder::new().spawn_scoped(scope, move || {
                let mut buf = Vec::new();
                for group in paths.chunks(GROUP).skip(i).step_by(count) {
                    let rows: Vec<_> = group
                        .iter()
                        .map(|p| {
                            read(p, &mut buf).and_then(|reason| match reason {
                                Some(s) => Ok(Err(s)),
                                None => visit(p, &buf).map(Ok),
                            })
                        })
                        .collect();
                    if tx.send(rows).is_err() {
                        break;
                    }
                }
            })?;
        }
        for (i, group) in paths.chunks(GROUP).enumerate() {
            let rows = receivers[i % count].recv().map_err(io::Error::other)?;
            for (p, row) in group.iter().zip(rows) {
                emit(p, row?)?;
            }
        }
        Ok(())
    })
}
pub(super) fn many(root: &str, keys: &[&str], out: &mut impl Write) -> io::Result<u8> {
    let machine = aho_corasick::AhoCorasick::builder()
        .kind(Some(aho_corasick::AhoCorasickKind::ContiguousNFA))
        .build(keys)
        .map_err(io::Error::other)?;
    let mut hit = false;
    let mut skipped = std::collections::BTreeMap::new();
    let listing = paths(root, false)?;
    for (_, reason) in &listing.skipped {
        *skipped.entry(*reason).or_insert(0usize) += 1;
    }
    scan(
        &listing.paths,
        many_readers(listing.paths.len()),
        |path, data| {
            let mut bytes = Vec::new();
            if machine.is_match(data) {
                let doc = Document {
                    path: path.to_owned(),
                    data: data.to_vec(),
                    ..Default::default()
                };
                doc.name(true)?;
                doc.matching_lines(|s| machine.find(s).map(|x| x.start()), &mut bytes)?;
            }
            Ok(bytes)
        },
        |path, result| {
            match result {
                Ok(bytes) => {
                    hit |= !bytes.is_empty();
                    out.write_all(&bytes)?;
                }
                Err(reason) => {
                    *skipped.entry(reason).or_insert(0usize) += 1;
                    // Name only text that a reader could expect to find here.
                    match reason {
                        "size" => writeln!(out, "{}:0:skipped (>2 MiB)", path.display())?,
                        "generated" => writeln!(out, "{}:0:skipped (generated)", path.display())?,
                        _ => (),
                    }
                }
            }
            Ok(())
        },
    )?;
    if !skipped.is_empty() {
        let counts: Vec<_> = skipped
            .iter()
            .map(|(why, n)| format!("{n} {why}"))
            .collect();
        writeln!(out, "{root}:0:skipped ({})", counts.join(", "))?;
    }
    Ok(u8::from(!hit))
}

impl Index {
    pub fn with_sources<T>(
        &self,
        root: &str,
        queries: &[&str],
        changes: &[(String, usize, usize)],
        run: impl FnOnce(&mut Sources<'_>) -> io::Result<T>,
    ) -> io::Result<T> {
        let Listing { paths, skipped } = paths(root, true)?;
        let mut skipped: Vec<_> = skipped
            .into_iter()
            .filter(|(_, reason)| *reason == "inner repository")
            .map(|(path, _)| path)
            .collect();
        let mut cache = self
            .1
            .lock()
            .map_err(|_| io::Error::other("index unavailable"))?;
        let mut previous = std::mem::take(&mut cache.files)
            .into_iter()
            .map(|d| (d.path.clone(), d))
            .collect::<std::collections::HashMap<_, _>>();
        let mut literal_only = Vec::new();
        let mut lexical =
            std::collections::HashMap::<String, serde_json::Map<String, serde_json::Value>>::new();
        let mut parsed = 0;
        let mut binary = 0;
        let mut budget = 32usize << 20;
        let mut parse_bytes = if !changes.is_empty() {
            MAX_TEXT
        } else if paths.len() > 128 {
            192 << 10
        } else {
            MAX_TEXT
        };
        let filters: Vec<_> = queries
            .iter()
            .copied()
            .filter(|s| !s.is_empty())
            .map(|s| (s, Finder::new(s)))
            .collect();
        let mut changed = std::collections::HashSet::new();
        for (path, _, _) in changes {
            changed.insert(path.as_str());
        }
        scan(
            &paths,
            4,
            |path, data| {
                let name = path.to_str().unwrap();
                let mut hits = Vec::new();
                for (q, finder) in &filters {
                    let mut offset = 0;
                    let mut line = 1;
                    let mut numbers = Vec::new();
                    while let Some(i) = finder.find(&data[offset..]) {
                        line += memchr_iter(b'\n', &data[offset..offset + i]).count();
                        numbers.push(line);
                        offset += i;
                        if let Some(n) = memchr(b'\n', &data[offset..]) {
                            offset += n + 1;
                            line += 1
                        } else {
                            break;
                        }
                    }
                    if !numbers.is_empty() {
                        hits.push((*q, numbers))
                    }
                }
                let selected = paths.len() <= 128
                    || changed.contains(name)
                    || !hits.is_empty()
                    || filters.iter().any(|(q, _)| {
                        q.contains(' ')
                            && q.split_whitespace()
                                .all(|term| memchr::memmem::find(data, term.as_bytes()).is_some())
                    });
                Ok((hits, selected.then(|| data.to_vec())))
            },
            |path, result| {
                let name = path.to_str().unwrap();
                let (hits, data) = match result {
                    Ok(v) => v,
                    Err(reason) => {
                        binary += usize::from(reason == "binary");
                        skipped.push(name.to_owned());
                        return Ok(());
                    }
                };
                let hits_empty = hits.is_empty();
                for (q, lines) in hits {
                    lexical
                        .entry(q.to_owned())
                        .or_default()
                        .insert(name.to_owned(), json!(lines));
                }
                let Some(data) = data else { return Ok(()) };
                if !symbols::supported(name) || data.len() > parse_bytes {
                    if !hits_empty || changed.contains(name) {
                        literal_only.push(name.to_string())
                    }
                    return Ok(());
                }
                parse_bytes -= data.len();
                let symbols = if let Some(old) = previous.remove(path).filter(|d| d.data == data) {
                    old.symbols.unwrap()
                } else {
                    let Ok(s) = symbols::parse(name, &data) else {
                        skipped.push(name.to_owned());
                        return Ok(());
                    };
                    parsed += 1;
                    Box::new(s)
                };
                if let Some(rem) = budget.checked_sub(symbols.weight()) {
                    budget = rem;
                    cache.files.push(Document {
                        path: path.to_path_buf(),
                        data,
                        symbols: Some(symbols),
                        ..Default::default()
                    });
                } else {
                    skipped.push(name.to_owned())
                }
                Ok(())
            },
        )?;
        let inputs = cache
            .files
            .iter()
            .map(|d| symbols::Source {
                path: d.path.to_str().unwrap(),
                data: &d.data,
                symbols: d.symbols.as_deref().unwrap(),
            })
            .collect::<Vec<_>>();
        let stats = json!({"sources":inputs.len(),"scanned":paths.len(),"parsed":parsed,"binary_skipped":binary,"root":root,"skipped":skipped,"literal_only":literal_only,"excluded_dirs":EXCLUDED});
        run(&mut Sources {
            inputs,
            stats,
            lexical,
        })
    }
}
