//! Release-only installer. The signed executable pins the three verified payloads.
use std::{
    env,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Error, ErrorKind, Result},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};

const PACKAGE: [(&str, &str, &str); 3] = [
    ("lib", "libjcore.dylib", env!("CORE_DIGEST")),
    ("bin", "jutils", env!("CLI_DIGEST")),
    ("bin", "jutils-agent", env!("AGENT_DIGEST")),
];

fn output(cmd: &mut Command) -> Result<String> {
    let result = cmd.env_clear().env("PATH", "/usr/bin:/bin").output()?;
    if !result.status.success() {
        return Err(Error::other(format!("verification failed: {cmd:?}")));
    }
    String::from_utf8(result.stdout).map_err(Error::other)
}

fn account() -> Result<(u32, PathBuf)> {
    let id = |flag| output(Command::new("/usr/bin/id").arg(flag));
    let uid = id("-u")?;
    if uid != id("-ru")? || id("-g")? != id("-rg")? || uid.trim() == "0" {
        return Err(Error::other("run as your ordinary user"));
    }
    let entry = id("-P")?;
    let home = entry
        .split(':')
        .nth(8)
        .ok_or_else(|| Error::other("no home"))?;
    Ok((uid.trim().parse().map_err(Error::other)?, home.into()))
}

fn protected(path: &Path, uid: u32, directory: bool) -> Result<()> {
    let meta = path.symlink_metadata()?;
    let kind = if directory {
        meta.is_dir()
    } else {
        meta.is_file()
    };
    if !kind
        || meta.uid() != uid
        || meta.mode() & 0o022 != 0
        || output(Command::new("/bin/ls").arg("-ldne").arg(path))?
            .lines()
            .skip(1)
            .any(|ace| !ace.contains(" deny "))
    {
        return Err(Error::other(format!("unprotected {}", path.display())));
    }
    Ok(())
}

fn directory(path: &Path, uid: u32) -> Result<()> {
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => fs::set_permissions(path, fs::Permissions::from_mode(0o700))?,
        Err(e) if e.kind() == ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e),
    }
    protected(path, uid, true)
}

fn digest(path: &Path) -> Result<String> {
    let hash = output(
        Command::new("/usr/bin/shasum")
            .args(["-a", "256"])
            .stdin(File::open(path)?),
    )?;
    Ok(hash
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_owned())
}

struct Stage(PathBuf);

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn install(src: &Path, home: &Path, uid: u32) -> Result<()> {
    if !home.is_absolute() || home.canonicalize()? != home {
        return Err(Error::other("expected a physical home directory"));
    }
    protected(home, uid, true)?;
    let local = home.join(".local");
    directory(&local, uid)?;
    let lock = File::open(&local)?;
    lock.try_lock().map_err(Error::other)?;
    for dir in ["bin", "lib"] {
        directory(&local.join(dir), uid)?;
    }
    let mut plan = Vec::new();
    for (dir, name, pin) in PACKAGE {
        let dir = local.join(dir);
        let dest = dir.join(name);
        let previous = dir.join(format!(".{name}.previous"));
        for path in [&dest, &previous] {
            if let Err(e) = protected(path, uid, false)
                && e.kind() != ErrorKind::NotFound
            {
                return Err(e);
            }
        }
        let source = src.join(name);
        if !source.symlink_metadata()?.is_file() {
            return Err(Error::other("expected a regular release file"));
        }
        let tmp = dir.join(format!(".{name}.stage.{}", std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&tmp)?;
        let stage = Stage(tmp);
        io::copy(&mut File::open(source)?, &mut file)?;
        // Creation modes are filtered by umask. Set the exact mode on our open inode.
        file.set_permissions(fs::Permissions::from_mode(0o700))?;
        if file.metadata()?.mode() & 0o7777 != 0o700 {
            return Err(Error::other(format!("unusable staged mode for {name}")));
        }
        file.sync_all()?;
        drop(file);
        protected(&stage.0, uid, false)?;
        if digest(&stage.0)? != pin {
            return Err(Error::other(format!(
                "release identity mismatch for {name}"
            )));
        }
        output(
            Command::new("/usr/bin/codesign")
                .args(["--verify", "--strict", "--all-architectures"])
                .arg(&stage.0),
        )?;
        let mut backup = dest.try_exists()?;
        if backup {
            match Command::new("/usr/bin/cmp")
                .env_clear()
                .arg("-s")
                .arg(&dest)
                .arg(&stage.0)
                .status()?
                .code()
            {
                Some(0) if dest.metadata()?.mode() & 0o700 == 0o700 => continue,
                // A mode-only repair must keep the last different build.
                Some(0) => backup = false,
                Some(1) => (),
                _ => return Err(Error::other("cannot compare installed file")),
            }
        }
        plan.push((stage, dest, previous, backup));
    }
    // Finish all checks and retain every old inode before publishing any file.
    for (stage, dest, previous, needs_backup) in &plan {
        if *needs_backup {
            let tmp = stage.0.with_extension("old");
            fs::hard_link(dest, &tmp)?;
            let backup = Stage(tmp);
            fs::rename(&backup.0, previous)?;
        }
    }
    for (stage, dest, _, _) in plan {
        fs::rename(&stage.0, dest)?;
    }
    Ok(())
}

fn main() -> Result<()> {
    let (uid, home) = account()?;
    let exe = env::current_exe()?;
    install(exe.parent().unwrap(), &home, uid)
}

#[test]
fn package_install_is_pinned_private_and_recoverable() -> Result<()> {
    use std::os::unix::fs::symlink;
    let (uid, _) = account()?;
    let src = env::current_dir()?;
    let home = src.join("test home");
    directory(&src.join("fresh"), uid)?;
    assert_eq!(src.join("fresh").metadata()?.mode() & 0o777, 0o700);
    let bin = home.join(".local/bin");
    let lib = home.join(".local/lib");
    let fake = src.join("substituted");
    for dir in [&home, &home.join(".local"), &bin, &fake] {
        fs::create_dir(dir)?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    symlink(&home, &lib)?;
    let run = || install(&src, &home, uid);
    assert!(run().is_err());
    fs::remove_file(&lib)?;
    fs::create_dir(&lib)?;
    fs::set_permissions(&lib, fs::Permissions::from_mode(0o777))?;
    assert!(run().is_err());
    fs::set_permissions(&lib, fs::Permissions::from_mode(0o700))?;
    output(
        Command::new("/bin/chmod")
            .args(["+a", "everyone allow add_file"])
            .arg(&lib),
    )?;
    assert!(protected(&lib, uid, true).is_err());
    output(Command::new("/bin/chmod").arg("-N").arg(&lib))?;
    let mut old = Vec::new();
    for (dir, name, _) in PACKAGE {
        let dest = home.join(".local").join(dir).join(name);
        fs::write(&dest, b"prior build")?;
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o700))?;
        old.push(File::open(dest)?);
        let source = if name == "libjcore.dylib" {
            "libjcore-aarch64.dylib"
        } else {
            name
        };
        fs::hard_link(src.join(source), fake.join(name))?;
    }
    let error = install(&fake, &home, uid).unwrap_err();
    assert!(
        error.to_string().contains("identity mismatch for libjcore"),
        "{error}"
    );
    for (dir, name, _) in PACKAGE {
        assert_eq!(
            fs::read(home.join(".local").join(dir).join(name))?,
            b"prior build"
        );
    }
    assert_eq!(fs::read_dir(&bin)?.count(), 2);
    assert_eq!(fs::read_dir(&lib)?.count(), 1);
    let mut installed = Vec::new();
    for round in 0..2 {
        run()?;
        for (i, (dir, name, _)) in PACKAGE.iter().enumerate() {
            let dir = home.join(".local").join(dir);
            let dest = dir.join(name);
            let meta = dest.metadata()?;
            let previous = dir.join(format!(".{name}.previous"));
            assert_eq!(
                previous.metadata()?.ino(),
                old[i].metadata()?.ino(),
                "{name}"
            );
            assert_eq!(meta.mode() & 0o777, 0o700, "{name}");
            if round == 0 {
                assert!(fs::read(&dest)? == fs::read(src.join(name))?);
                assert_ne!(meta.ino(), old[i].metadata()?.ino());
                installed.push(meta.ino());
                if *name == "jutils" {
                    // Also repair an identical non-executable copy left by the old installer.
                    fs::set_permissions(&dest, fs::Permissions::from_mode(0o600))?;
                }
            } else if *name == "jutils" {
                assert!(fs::read(dest)? == fs::read(src.join(name))?);
            } else {
                assert_eq!(meta.ino(), installed[i], "{name}");
            }
        }
    }
    assert_eq!(fs::read_dir(&bin)?.count(), 4);
    assert_eq!(fs::read_dir(&lib)?.count(), 2);
    Ok(())
}
