//! Physical reads. Tracked generated files obey the same ignore rules as untracked
//! ones. For rules that `ignored` leaves open, Git's own parser reads them against an
//! empty private index.
#[path = "ignored.rs"]
mod ignored;
use super::*;
use crate::crowd::{SMALL, THREADS, Turns};
use serde_json::json;
use std::{
    process::{Command, Stdio},
    sync::Arc,
};

const MAX_FILE: u64 = 2 << 20;
// /usr/bin/git only looks up one of these, which takes longer than the listing.
const GITS: [&str; 2] = [
    "/Library/Developer/CommandLineTools/usr/bin/git",
    "/Applications/Xcode.app/Contents/Developer/usr/bin/git",
];
pub(crate) use crate::files::privacy::private;
/// Why a folder of `left_out` is not read.
const TOOL: &str = "tool folder";
/// Folder names that are only read when the root names them.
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

/// The files below `root`, seen from the folder `base`, and the folders that only `names`
/// leaves out.
fn listed(base: &str, root: &str, names: &[&str]) -> io::Result<(Vec<u8>, Vec<String>)> {
    let scratch = tempfile::tempdir()?;
    for d in ["objects", "refs"] {
        std::fs::create_dir(scratch.path().join(d))?;
    }
    std::fs::write(scratch.path().join("HEAD"), "ref: refs/heads/main\n")?;
    let program = GITS.into_iter().find(|p| Path::new(p).is_file());
    let git = |args: &[&str]| {
        let mut git = Command::new(program.unwrap_or("/usr/bin/git"));
        git.env_clear()
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(["--no-optional-locks", "--git-dir"])
            .arg(scratch.path())
            .args(["--work-tree", "."])
            .args(args)
            .current_dir(base);
        git
    };
    let list = |args: &[&str]| {
        let mut git = git(&["--literal-pathspecs", "ls-files", "--others", "-z"]);
        git.args(args).arg("--exclude-per-directory=.gitignore");
        for d in names {
            git.arg(format!("--exclude={d}/"));
        }
        // Git opens neither of these, so one without the right to read it is no error.
        crate::session_git::exclude_private(&mut git);
        git.args(["--", root]);
        git
    };
    let failed = || io::Error::other("cannot enumerate project files");
    // Git names what it leaves out in a listing of its own. Both run at the same time.
    let cut = list(&["--ignored", "--directory"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let files = list(&[]).output();
    let cut = cut.wait_with_output()?;
    let files = files?;
    for output in [&files, &cut] {
        if !output.status.success() || !output.stderr.is_empty() {
            return Err(failed());
        }
    }
    let folder = |raw: &[u8]| {
        let path = std::str::from_utf8(raw).ok()?.strip_suffix('/')?;
        let name = path.rsplit('/').next()?;
        names.contains(&name).then(|| path.to_owned())
    };
    let mut cut: Vec<_> = cut.stdout.split(|&b| b == 0).filter_map(folder).collect();
    if !cut.is_empty() {
        // What the project ignores itself is no news. The step in front keeps `:` an ordinary sign.
        let asked = scratch.path().join("asked");
        let all: String = cut.iter().map(|path| format!("./{path}\0")).collect();
        std::fs::write(&asked, all)?;
        let output = git(&["check-ignore", "--no-index", "-z", "--stdin"])
            .stdin(std::fs::File::open(asked)?)
            .output()?;
        // 1 means that it ignores none of them.
        if !matches!(output.status.code(), Some(0 | 1)) || !output.stderr.is_empty() {
            return Err(failed());
        }
        let own: std::collections::HashSet<_> = output.stdout.split(|&b| b == 0).collect();
        cut.retain(|path| !own.contains(format!("./{path}").as_bytes()));
    }
    Ok((files.stdout, cut))
}

/// A repository below the current folder is listed from its own top. Seen from
/// outside, Git names it as a single entry and nothing in it.
pub(crate) fn split(root: &str) -> (&str, &str) {
    let ends = root.match_indices('/').map(|(i, _)| i).chain([root.len()]);
    ends.rev()
        .find(|&i| {
            Path::new(&root[..i])
                .join(".git")
                .symlink_metadata()
                .is_ok()
        })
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

/// The folders and rule files that decide what a listing holds, each with its stamp from before it
/// was read. A rule file without one did not exist.
type Facts = Vec<(PathBuf, Option<Stamp>)>;

/// None when a folder or file has no stamp, or when Git made the listing.
struct Proof(Mutex<Option<Facts>>);

impl Proof {
    fn new() -> Self {
        Self(Mutex::new(Some(Vec::new())))
    }

    /// Comes before the folder or rule file is read.
    fn note(&self, path: PathBuf) {
        if self.0.lock().unwrap().is_none() {
            return;
        }
        let stamp = Stamp::of(&path);
        let mut all = self.0.lock().unwrap();
        if stamp.is_none() && !missing(&path) {
            *all = None;
        } else if let Some(all) = &mut *all {
            all.push((path, stamp));
        }
    }

    fn end(&self) {
        *self.0.lock().unwrap() = None;
    }
}

fn missing(path: &Path) -> bool {
    let gone = |e: io::Error| e.kind() == io::ErrorKind::NotFound;
    path.symlink_metadata().is_err_and(gone)
}

/// The last listing of a session. It is the present one while no folder and no rule has changed.
struct Kept {
    root: String,
    /// The repository that holds the root.
    base: String,
    facts: Facts,
    listing: Arc<Listing>,
}

impl Kept {
    fn present(&self) -> bool {
        split(&self.root).0 == self.base
            && (self.facts.iter()).all(|(path, stamp)| match stamp {
                Some(_) => Stamp::of(path) == *stamp,
                None => missing(path),
            })
    }
}

/// More folders and files than this are listed each time.
const KEPT: usize = 32_768;

impl Index {
    fn listing(&self, root: &str, source: bool, turns: &Turns) -> io::Result<Arc<Listing>> {
        validate_root(root)?;
        let locked = || {
            self.2
                .lock()
                .map_err(|_| io::Error::other("index unavailable"))
        };
        let place = usize::from(source);
        let old = locked()?.listings[place].take();
        if let Some(kept) = old.filter(|kept| kept.root == root && kept.present()) {
            let listing = kept.listing.clone();
            locked()?.listings[place] = Some(kept);
            return Ok(listing);
        }
        let (proof, base) = (Proof::new(), split(root).0.to_owned());
        let listing = Arc::new(paths(root, source, turns, &proof)?);
        if let Some(facts) = proof.0.into_inner().unwrap()
            && facts.len() + listing.paths.len() <= KEPT
        {
            locked()?.listings[place] = Some(Kept {
                root: root.to_owned(),
                base,
                facts,
                listing: listing.clone(),
            });
        }
        Ok(listing)
    }
}

fn paths(root: &str, source: bool, turns: &Turns, proof: &Proof) -> io::Result<Listing> {
    open(Path::new(root), true)?;
    let explicit = root.split('/').any(|p| EXCLUDED.contains(&p));
    let (base, below) = if explicit { (root, ".") } else { split(root) };
    // Who names such a folder as the root wants its files. The rules of the project still count.
    let mut out = left_out();
    out.retain(|name| !below.split('/').any(|part| part == *name));
    let (names, cut) = match ignored::files(base, below, &out, turns, proof) {
        Some(got) => got,
        None => {
            proof.end();
            // Others can have the turn while Git works.
            turns.pause();
            let (names, cut) = listed(base, below, &out)?;
            let names = names
                .split(|&b| b == 0)
                .filter(|s| !s.is_empty())
                .filter(|s| {
                    !s.split(|&b| b == b'/')
                        .any(crate::files::privacy::component)
                })
                .map(|raw| std::str::from_utf8(raw).map(str::to_owned))
                .collect::<Result<_, _>>()
                .map_err(|_| io::Error::other("non-UTF8 project path"))?;
            (names, cut)
        }
    };
    let mut paths = Vec::new();
    let full = |p: String| match base {
        "." => PathBuf::from(p),
        _ => Path::new(base).join(p),
    };
    let mut skipped: Vec<_> = cut
        .into_iter()
        .filter(|p| !private(p))
        .map(|p| (format!("{}/", full(p).display()), TOOL))
        .collect();
    for p in names {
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
            && !(symbols::supported(&p)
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
    fn files_of_every_size_are_read_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("x");
        let mut data = b"old".to_vec();
        for size in [
            0,
            1,
            SMALL - 1,
            SMALL,
            SMALL + 1,
            3 * SMALL,
            MAX_FILE as usize,
        ] {
            let text: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            std::fs::write(&path, &text).unwrap();
            assert_eq!(read(&path, &mut data).unwrap(), None);
            assert!(data == text, "{size}");
        }
        std::fs::write(&path, vec![b'x'; MAX_FILE as usize + 1]).unwrap();
        assert_eq!(read(&path, &mut data).unwrap(), Some("size"));
    }

    #[test]
    fn a_stamp_is_never_newer_than_the_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap().join("a");
        std::fs::write(&path, "first").unwrap();
        let (mut stamp, mut data) = (None, Vec::new());
        let change = |file: &File| {
            stamp = Stamp::open(file);
            std::fs::write(&path, "later").unwrap();
        };
        assert_eq!(stamped(&path, &mut data, change).unwrap(), None);
        assert_eq!(data, b"later");
        assert!(stamp.is_some() && Stamp::of(&path) != stamp);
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
        assert_eq!(
            ignored::files(base, "src", &left_out(), &Turns::new(), &Proof::new())
                .unwrap()
                .0,
            want
        );
        std::fs::write(dir.path().join(".gitignore"), "a\\ b\n!src/KeYs/\n").unwrap();
        assert!(ignored::files(base, "src", &left_out(), &Turns::new(), &Proof::new()).is_none());
        use std::os::unix::fs::PermissionsExt;
        let private = dir.path().join("src/KeYs");
        let saved = private.metadata().unwrap().permissions();
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o0)).unwrap();
        let result = listed(base, "src", &left_out());
        std::fs::set_permissions(&private, saved).unwrap();
        assert_eq!(result.unwrap().0, b"src/keys2/a\0");
    }

    /// A folder with an own `.git`. In `target` no rule above the root would count.
    fn project() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir_in(".").unwrap();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::fs::create_dir_all(dir.path().join("a/b")).unwrap();
        let root = dir.path().strip_prefix(std::env::current_dir().unwrap());
        let root = root.unwrap().to_str().unwrap().to_owned();
        (dir, root)
    }

    #[test]
    fn a_listing_is_kept_until_a_folder_or_a_rule_changes() {
        use std::fs::{create_dir, create_dir_all, remove_dir, remove_file, write};
        let (dir, root) = project();
        let (top, inner) = (dir.path(), dir.path().join("a/b"));
        let git = inner.join(".git");
        let (above, rules, own) = (
            top.join(".gitignore"),
            top.join("a/.gitignore"),
            inner.join(".gitignore"),
        );
        write(inner.join("one.rs"), "").unwrap();
        write(top.join("a/three.rs"), "").unwrap();
        write(&rules, "*.log\n").unwrap();
        let (index, root) = (Index::default(), format!("{root}/a"));
        // A repository that appears above a folder changes nothing in the folder itself.
        write(&above, "one.rs\n").unwrap();
        write(inner.join("two.rs"), "").unwrap();
        let low = format!("{root}/b");
        let low = || {
            let listing = index.listing(&low, true, &Turns::new()).unwrap();
            listing.paths.len()
        };
        assert_eq!(low(), 1);
        create_dir(top.join("a/.git")).unwrap();
        assert_eq!(low(), 2);
        remove_dir(top.join("a/.git")).unwrap();
        remove_file(&above).unwrap();
        remove_file(inner.join("two.rs")).unwrap();
        let list = || index.listing(&root, true, &Turns::new()).unwrap();
        let mut last = list();
        type Change<'a> = &'a dyn Fn() -> io::Result<()>;
        let changes: &[(&str, usize, Change)] = &[
            ("a new file", 3, &|| write(inner.join("two.rs"), "")),
            ("a rule", 2, &|| write(&rules, "two.*\n")),
            ("a rule file", 1, &|| write(&own, "o*\n")),
            ("no rule file", 2, &|| remove_file(&own)),
            ("a rule file above", 1, &|| write(&above, "one.rs\n")),
            ("a rule above", 2, &|| write(&above, "two.rs\n")),
            ("a repository above", 2, &|| create_dir(top.join("a/.git"))),
            ("a rule of it", 3, &|| write(&rules, "")),
            // Git makes this listing, so it is the last one here.
            ("a repository below", 1, &|| {
                create_dir_all(git.join("refs"))?;
                create_dir(git.join("objects"))?;
                write(git.join("HEAD"), "ref: refs/heads/main\n")
            }),
        ];
        for (what, count, change) in changes {
            assert!(Arc::ptr_eq(&last, &list()), "before {what}");
            write(inner.join("one.rs"), *what).unwrap();
            write(top.join(what), "").unwrap();
            assert!(Arc::ptr_eq(&last, &list()), "nothing of the listing");
            change().unwrap();
            last = list();
            let sources = |path: &&PathBuf| path.extension().is_some_and(|end| end == "rs");
            assert_eq!(last.paths.iter().filter(sources).count(), *count, "{what}");
        }
    }

    #[test]
    fn a_folder_without_a_stamp_ends_the_kept_listing() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (none, link) = (root.join("none"), root.join("link"));
        // There is something, but it has no stamp.
        std::os::unix::fs::symlink(".", &link).unwrap();
        let proof = Proof::new();
        let facts = |path: &Path| {
            proof.note(path.to_owned());
            proof.0.lock().unwrap().as_ref().map(Vec::len)
        };
        let facts = [&root, &none, &link, &root].map(|path| facts(path));
        assert_eq!(facts, [Some(1), Some(2), None, None]);
    }

    /// One session lives through all changes. A new one says each time what is right.
    #[test]
    fn a_warm_session_answers_like_a_new_one() {
        use std::{
            fs,
            os::unix::fs::{FileExt, PermissionsExt, symlink},
        };
        // JUTILS_CASES=5000 for the long comparison.
        let steps: usize = std::env::var("JUTILS_CASES").map_or(120, |v| v.parse().unwrap());
        let mut seed = std::env::var("JUTILS_SEED").map_or(5u64, |v| v.parse().unwrap());
        let mut pick = |n: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        const TEXTS: &[&str] = &[
            "fn alpha() { gamma() }\n",
            "fn gamma() { alpha() }\n",
            "fn other() { alpha() }\n",
            "fn alpha() {}\nfn alpha_two() {}\n",
            "alpha\0",
            "",
        ];
        const NAMES: &[&str] = &["one.rs", "two.rs", "three.py", "four.log", "five.txt"];
        const FOLDERS: &[&str] = &["", "a", "a/b", "c", "c/d"];
        const RULES: &[&str] = &["*.log\n", "one.rs\n", "b/\n", "!one.rs\n", "/two*\nd\n", ""];
        let (dir, root) = project();
        let mapped = dir.path().join("mapped.rs");
        fs::write(&mapped, TEXTS[0]).unwrap();
        let map = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&mapped)
            .unwrap();
        // SAFETY: the file has this size until the end, and the map stays until the process ends.
        let map = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                TEXTS[0].len(),
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                map.as_raw_fd(),
                0,
            )
        };
        assert_ne!(map, libc::MAP_FAILED);
        let ask = |index: &Index, root: &str, query: &str| {
            let answer = index.with_sources(root, &[query], &[], |sources| {
                let mut answer = sources.query(query, &[], true)?;
                for key in ["reused", "rescanned", "parsed"] {
                    answer["index"].as_object_mut().unwrap().remove(key);
                }
                Ok(answer)
            });
            let mut many = Vec::new();
            let status = index.project_many(root, &["alpha", "gamma"], &mut many);
            (
                answer.map_err(|e| e.to_string()),
                status.map_err(|e| e.to_string()),
                String::from_utf8(many).unwrap(),
            )
        };
        let warm = Index::default();
        let (mut last, mut git) = (String::new(), None);
        for step in 0..steps {
            // Git makes each listing while there is a repository below. That is slow and never kept.
            if let Some(git) = git.take() {
                fs::remove_dir(git).unwrap();
            }
            let mut place = || dir.path().join(FOLDERS[pick(FOLDERS.len())]);
            let (folder, second) = (place(), place());
            let (path, other) = (
                folder.join(NAMES[pick(NAMES.len())]),
                second.join(NAMES[pick(NAMES.len())]),
            );
            let text = TEXTS[pick(TEXTS.len())];
            let kind = pick(17);
            // Not every change is possible at each moment. Then nothing changes.
            let _ = match kind {
                0..=3 => fs::write(&path, text),
                4 | 5 => fs::OpenOptions::new()
                    .write(true)
                    .open(&path)
                    .and_then(|f| {
                        let time = f.metadata()?.modified()?;
                        f.write_at(b"fn delta", 0)?;
                        f.set_modified(time)
                    }),
                6 => fs::remove_file(&path),
                7 => fs::rename(&path, &other),
                8 => fs::rename(&path, dir.path().join(".git/x"))
                    .and_then(|()| fs::rename(&other, &path))
                    .and_then(|()| fs::rename(dir.path().join(".git/x"), &other)),
                9 if folder != dir.path() => fs::rename(&folder, &second),
                10 => fs::create_dir_all(&folder),
                11 => fs::hard_link(&path, &other),
                12 => fs::write(folder.join(".gitignore"), RULES[pick(RULES.len())]),
                13 => fs::remove_file(folder.join(".gitignore")),
                14 if folder != dir.path() => {
                    let path = folder.join(".git");
                    fs::create_dir_all(&path).map(|()| git = Some(path))
                }
                15 => {
                    let _ = fs::remove_file(&other);
                    symlink(&path, &other)
                }
                16 => {
                    // SAFETY: inside of the map.
                    unsafe { map.cast::<u8>().add(3).write_volatile(b'a' + pick(3) as u8) };
                    Ok(())
                }
                _ => Ok(()),
            };
            let below = ["", "", "", "/a", "/c"][pick(5)];
            let query = ["alpha", "alpha", "gamma", "alpha gamma"][pick(4)];
            let ask = |index: &Index| ask(index, &format!("{root}{below}"), query);
            let want = ask(&Index::default());
            assert_eq!(ask(&warm), want, "step {step}, change {kind}");
            assert_eq!(ask(&warm), want, "step {step}, asked again");
            if step % 16 == 0 && path.is_file() {
                fs::set_permissions(&path, PermissionsExt::from_mode(0o000)).unwrap();
                assert_eq!(ask(&warm), ask(&Index::default()), "step {step}, closed");
                fs::set_permissions(&path, PermissionsExt::from_mode(0o644)).unwrap();
                assert_eq!(ask(&warm), want, "step {step}, open again");
            }
            last = want.2;
        }
        assert!(!last.is_empty());
    }

    #[test]
    fn files_without_symbols_keep_their_place() {
        let (dir, root) = project();
        // More than one group of files, each with those that are binary or no text.
        let kinds: [&[u8]; 4] = [b"", b"\0", b"\xff", b""];
        let names: Vec<_> = (0..40).map(|i| format!("{root}/f{i:02}.rs")).collect();
        for (i, name) in names.iter().enumerate() {
            let text = [b"fn one() {}\n//", &[b'x'; 40_000][..], kinds[i % 4]].concat();
            std::fs::write(name, text).unwrap();
        }
        let (index, none) = (Index::default(), json!([]));
        let ask = || {
            let run = |sources: &mut Sources<'_>| sources.query("one", &[], false);
            index.with_sources(&root, &["one"], &[], run).unwrap()["index"].take()
        };
        let want: Vec<_> = (0..40).filter(|i| matches!(i % 4, 1 | 2)).collect();
        let want = json!(want.iter().map(|&i| &names[i]).collect::<Vec<_>>());
        for parsed in [20, 0] {
            let got = ask();
            assert_eq!((&got["skipped"], &got["literal_only"]), (&want, &none));
            assert_eq!(
                (&got["sources"], &got["parsed"]),
                (&json!(20), &json!(parsed))
            );
        }
        drop(dir);
    }

    /// Another agent has closed a file or writes it. Then the next request parsed all files again.
    #[test]
    fn a_request_that_fails_loses_no_symbols() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let (dir, root) = project();
        for name in ["a.rs", "b.rs", "c.rs"] {
            fs::write(dir.path().join(name), "fn one() {}\n").unwrap();
        }
        let index = Index::default();
        let parsed = || {
            let run = |sources: &mut Sources<'_>| sources.query("one", &[], false);
            let answer = index.with_sources(&root, &["one"], &[], run).ok()?;
            answer["index"]["parsed"].as_u64()
        };
        let rights = |mode| {
            let rights = PermissionsExt::from_mode(mode);
            fs::set_permissions(dir.path().join("b.rs"), rights).unwrap();
        };
        assert_eq!(parsed(), Some(3));
        rights(0o000);
        assert_eq!(parsed(), None);
        rights(0o644);
        assert_eq!(parsed(), Some(0));
    }

    #[test]
    fn ignore_rules_mean_the_same_as_in_git() {
        // JUTILS_CASES=2000 for the long comparison.
        let cases: usize = std::env::var("JUTILS_CASES").map_or(100, |v| v.parse().unwrap());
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
                    let name = [".gitignore", ".GitIgnore"][usize::from(pick(3) == 0)];
                    std::fs::write(folder.join(name), text.join("\n")).unwrap();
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
            let Some((mut got, cut)) =
                ignored::files(base, root, &left_out(), &Turns::new(), &Proof::new())
            else {
                continue;
            };
            own += 1;
            got.sort();
            let (raw, mut same) = listed(base, root, &left_out()).unwrap();
            same.retain(|path| !private(path));
            same.sort();
            assert_eq!(cut, same, "case {case} root {root}");
            let raw = String::from_utf8(raw).unwrap();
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
pub(super) fn read(p: &Path, data: &mut Vec<u8>) -> io::Result<Option<&'static str>> {
    stamped(p, data, |_| ())
}

/// `ready` gets the file before it is read.
pub(super) fn stamped(
    p: &Path,
    data: &mut Vec<u8>,
    ready: impl FnOnce(&File),
) -> io::Result<Option<&'static str>> {
    let mut file = match open(p, false) {
        Ok(f) => f,
        Err(e) => {
            if p.is_symlink() {
                return Ok(Some("link"));
            }
            return Err(e.into());
        }
    };
    ready(&file);
    data.clear();
    data.reserve(SMALL);
    // SAFETY: read fills the start of the free room and says how much of it.
    unsafe {
        let n = libc::read(file.as_raw_fd(), data.as_mut_ptr().cast(), SMALL);
        // One read shows a file as it was at one moment. A longer one is checked at the end.
        if (0..SMALL as isize).contains(&n) {
            data.set_len(n as usize);
            return Ok(None);
        }
    }
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Ok(Some("special"));
    }
    if meta.len() > MAX_FILE {
        return Ok(Some("size"));
    }
    file.rewind()?;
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
    if end != data.len() || !same(&meta, &file.metadata()?) {
        return Err(io::Error::other(CHANGED));
    }
    Ok(None)
}

pub(super) fn excluded(data: &[u8]) -> Option<&'static str> {
    if memchr(0, data).is_some() {
        return Some("binary");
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
            return Some("generated");
        }
    }
    None
}
#[derive(Default)]
pub(super) struct State {
    /// One of all files and one of source files.
    listings: [Option<Kept>; 2],
    machine: Option<(Vec<String>, aho_corasick::AhoCorasick)>,
    sources: warm::Memo<Hits>,
}

#[derive(Default)]
struct Hits {
    lines: Vec<(usize, Vec<usize>)>,
    keywords: bool,
}

pub(super) fn many(
    index: &Index,
    root: &str,
    keys: &[&str],
    out: &mut impl Write,
) -> io::Result<u8> {
    let mut hit = false;
    let mut skipped = std::collections::BTreeMap::new();
    let turns = Turns::new();
    let listing = index.listing(root, false, &turns)?;
    for (_, reason) in &listing.skipped {
        *skipped.entry(*reason).or_insert(0usize) += 1;
    }
    let mut state = index
        .2
        .lock()
        .map_err(|_| io::Error::other("index unavailable"))?;
    if state
        .machine
        .as_ref()
        .is_none_or(|(terms, _)| terms != keys)
    {
        let machine = aho_corasick::AhoCorasick::builder()
            .kind(Some(aho_corasick::AhoCorasickKind::ContiguousNFA))
            .build(keys)
            .map_err(io::Error::other)?;
        state.machine = Some((keys.iter().map(|k| k.to_string()).collect(), machine));
    }
    let machine = &state.machine.as_ref().unwrap().1;
    let paths = &listing.paths;
    type Found = io::Result<Result<Vec<u8>, &'static str>>;
    let weight = |found: &Found| {
        found
            .as_ref()
            .map_or(1, |found| found.as_ref().map_or(1, Vec::capacity))
    };
    let search = |path: &Path, data: &[u8]| -> Found {
        let mut bytes = Vec::new();
        if machine.is_match(data) {
            let doc = Document {
                path: path.to_path_buf(),
                data: data.to_vec(),
                ..Default::default()
            };
            doc.name(true)?;
            doc.matching_lines(|s| machine.find(s).map(|x| x.start()), &mut bytes)?;
        }
        Ok(Ok(bytes))
    };
    let mut show = |path: &Path, found: Result<Vec<u8>, &'static str>| {
        let reason = match found {
            Ok(bytes) => {
                hit |= !bytes.is_empty();
                return out.write_all(&bytes);
            }
            Err(reason) => reason,
        };
        *skipped.entry(reason).or_insert(0usize) += 1;
        // Name only text that a reader could expect to find here.
        match reason {
            "size" => writeln!(out, "{}:0:skipped (>2 MiB)", path.display()),
            "generated" => writeln!(out, "{}:0:skipped (generated)", path.display()),
            _ => Ok(()),
        }
    };
    warm::each(
        paths.len(),
        &turns,
        !state.sources.is_empty(),
        // What a symbol query of this session has kept of an unchanged file.
        |i| {
            let found = search(&paths[i], state.sources.bytes(&paths[i])?);
            let size = weight(&found);
            Some((found, size))
        },
        |i, data| {
            let reason = read(&paths[i], data)?;
            turns.note(data.len());
            match reason.or_else(|| excluded(data)) {
                Some(reason) => Ok(Err(reason)),
                None => search(&paths[i], data),
            }
        },
        weight,
        |i, found| show(&paths[i], found?),
    )?;
    for (path, _) in (listing.skipped.iter())
        .filter(|(_, reason)| *reason == TOOL)
        .take(20)
    {
        writeln!(out, "{path}:0:skipped ({TOOL})")?;
    }
    if !skipped.is_empty() {
        let counts: Vec<_> = skipped
            .iter()
            .map(|(why, n)| format!("{n} {why}"))
            .collect();
        writeln!(out, "{root}:0:skipped ({})", counts.join(", "))?;
    }
    Ok(u8::from(!hit))
}

/// Gives the files their symbols on a few threads. One that cannot be parsed stays without.
fn parse(docs: &mut [(usize, Document)]) -> usize {
    let mut new: Vec<_> = (docs.iter_mut().map(|(_, doc)| doc))
        .filter(|doc| doc.symbols.is_none())
        .collect();
    let bytes: usize = new.iter().map(|doc| doc.data.len()).sum();
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    let (next, parsed) = (Mutex::new(new.iter_mut()), AtomicUsize::new(0));
    let work = || {
        loop {
            let Some(doc) = next.lock().unwrap().next() else {
                return;
            };
            if let Ok(symbols) = symbols::parse(doc.path.to_str().unwrap(), &doc.data) {
                doc.symbols = Some(Box::new(symbols));
                parsed.fetch_add(1, Ordering::Relaxed);
            }
        }
    };
    std::thread::scope(|scope| {
        // A thread is worth its start from about 8 KiB on.
        for _ in 1..(bytes >> 13).min(THREADS).min(cores) {
            // The parser is C and gets the room that a main thread has.
            let thread = std::thread::Builder::new().stack_size(8 << 20);
            let _ = thread.spawn_scoped(scope, work);
        }
        work();
    });
    parsed.into_inner()
}

impl Index {
    pub fn with_sources<T>(
        &self,
        root: &str,
        queries: &[&str],
        changes: &[(String, usize, usize)],
        run: impl FnOnce(&mut Sources<'_>) -> io::Result<T>,
    ) -> io::Result<T> {
        let turns = Turns::new();
        let listing = self.listing(root, true, &turns)?;
        let paths = &listing.paths;
        let mut skipped: Vec<_> = (listing.skipped.iter())
            .filter(|(_, reason)| matches!(*reason, "inner repository" | TOOL))
            .map(|(path, _)| path.clone())
            .collect();
        let mut cache = self
            .1
            .lock()
            .map_err(|_| io::Error::other("index unavailable"))?;
        let mut previous = std::mem::take(&mut cache.files)
            .into_iter()
            .map(|d| (d.path.clone(), d))
            .collect::<std::collections::HashMap<_, _>>();
        let mut chosen = Vec::new();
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
            .enumerate()
            .filter(|(_, s)| !s.is_empty())
            .map(|(i, s)| (i, s.to_owned(), Finder::new(s).into_owned()))
            .collect();
        let mut changed = std::collections::HashSet::new();
        for (path, _, _) in changes {
            changed.insert(path.as_str());
        }
        let mut state = self
            .2
            .lock()
            .map_err(|_| io::Error::other("index unavailable"))?;
        let scanned = state.sources.scan(
            root,
            queries,
            paths,
            &turns,
            |_, data| {
                let mut hits = Hits::default();
                let mut cost = 0;
                for (i, _, finder) in &filters {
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
                        cost += numbers.capacity() * size_of::<usize>() + 32;
                        hits.lines.push((*i, numbers));
                    }
                }
                hits.keywords = filters.iter().any(|(_, q, _)| {
                    q.contains(' ')
                        && q.split_whitespace()
                            .all(|term| memchr::memmem::find(data, term.as_bytes()).is_some())
                });
                Ok((hits, cost))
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
                let hits_empty = hits.lines.is_empty();
                for (i, lines) in &hits.lines {
                    lexical
                        .entry(queries[*i].to_owned())
                        .or_default()
                        .insert(name.to_owned(), json!(lines));
                }
                if paths.len() > 128 && !changed.contains(name) && hits_empty && !hits.keywords {
                    return Ok(());
                }
                if !symbols::supported(name) || data.len() > parse_bytes {
                    if !hits_empty || changed.contains(name) {
                        literal_only.push(name.to_string())
                    }
                    return Ok(());
                }
                parse_bytes -= data.len();
                let old = previous.remove(path).filter(|d| d.data == data);
                let doc = old.unwrap_or_else(|| Document {
                    path: path.to_path_buf(),
                    data: data.to_vec(),
                    ..Default::default()
                });
                chosen.push((skipped.len(), doc));
                Ok(())
            },
        );
        let (reused, rescanned) = match scanned {
            Ok(counts) => counts,
            Err(e) => {
                // One file ends the request. The next one needs the symbols of all others.
                let docs = chosen.into_iter().map(|(_, doc)| doc);
                let docs = docs.chain(previous.into_values());
                cache.files = docs.filter(|doc| doc.symbols.is_some()).collect();
                return Err(e);
            }
        };
        let mut late = 0;
        while !chosen.is_empty() {
            // The symbols of more files than these wait until the budget has taken them.
            let mut size = 0;
            let fits = |(_, doc): &&(usize, Document)| {
                size += doc.data.len();
                size <= 1 << 20
            };
            let count = chosen.iter().take_while(fits).count().max(1);
            let mut group: Vec<_> = chosen.drain(..count).collect();
            parsed += parse(&mut group);
            for (place, doc) in group {
                let weight = doc.symbols.as_ref().map(|symbols| symbols.weight());
                if let Some(rem) = weight.and_then(|weight| budget.checked_sub(weight)) {
                    budget = rem;
                    cache.files.push(doc);
                } else {
                    // In the order of the paths, between those that were skipped before.
                    skipped.insert(place + late, doc.path.to_str().unwrap().to_owned());
                    late += 1;
                }
            }
        }
        let inputs = cache
            .files
            .iter()
            .map(|d| symbols::Source {
                path: d.path.to_str().unwrap(),
                data: &d.data,
                symbols: d.symbols.as_deref().unwrap(),
            })
            .collect::<Vec<_>>();
        let stats = json!({"sources":inputs.len(),"scanned":paths.len(),"parsed":parsed,"reused":reused,"rescanned":rescanned,"binary_skipped":binary,"root":root,"skipped":skipped,"literal_only":literal_only,"excluded_dirs":EXCLUDED});
        run(&mut Sources {
            inputs,
            stats,
            lexical,
        })
    }
}
