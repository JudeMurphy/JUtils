//! What only Git can write. It gets the call as it is and begins at once, so a short call is no
//! slower. When it finds nothing for a moment, the search looks for the commits beside it. A second
//! Git gets only these and takes over as soon as it is further than the first one. Up to there both
//! have to write the same.
use std::fs::File;
use std::io::{ErrorKind, PipeReader, Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Where the commits come sooner than this, nobody overtakes Git.
const QUIET: Duration = Duration::from_millis(50);
/// Nobody takes over behind so much.
const KEPT: usize = 16 << 20;
/// So often the program looks if somebody still reads, in milliseconds.
const LOOK: i32 = 10;

struct First {
    git: Child,
    /// What it has written.
    said: Vec<u8>,
    /// Whether it had a message.
    loud: bool,
    /// The second one is further.
    over: bool,
}

/// `find` returns the second Git, or None in its place when it would write nothing. This returns
/// only when no program could start.
pub(crate) fn race(git: Command, find: impl FnOnce() -> Option<Option<Command>> + Send) {
    let Some((mut out, git, voice)) = start(git) else {
        return;
    };
    let first = Mutex::new(First {
        git,
        said: Vec::new(),
        loud: false,
        over: false,
    });
    std::thread::scope(|threads| {
        let second = || {
            let (start, mut before, mut spoke) = (Instant::now(), 0, Duration::ZERO);
            loop {
                std::thread::sleep(QUIET);
                let said = first.lock().unwrap().said.len();
                let now = start.elapsed();
                if said > before {
                    (before, spoke) = (said, now);
                } else if now >= spoke * 2 {
                    // It was quiet for as long as it took up to its last commit.
                    break;
                }
            }
            if before < KEPT
                && let Some(git) = find()
            {
                overtake(git, &first);
            }
        };
        // Without room for one more thread the first Git does all of it.
        let _ = std::thread::Builder::new().spawn_scoped(threads, second);
        let mut data = vec![0; 64 << 10];
        loop {
            let next = voice.next(&mut data);
            let mut first = first.lock().unwrap();
            if first.over {
                break;
            }
            match next {
                // Git would only notice that with its next commit, if there is one.
                None if !first.said.is_empty() && crate::caller::unread() => {
                    let _ = first.git.kill();
                    std::process::exit(0);
                }
                None => {}
                Some((_, 0)) => end(&mut first.git),
                Some((0, read)) => {
                    if first.said.len() < KEPT {
                        first.said.extend_from_slice(&data[..read]);
                    }
                    write(&mut out, &data[..read], &mut first.git);
                }
                Some((_, read)) => {
                    first.loud = true;
                    let _ = std::io::stderr().write_all(&data[..read]);
                }
            }
        }
    });
}

/// Ends the program when the second Git gets further. Returns when it is not the better one.
fn overtake(git: Option<Command>, first: &Mutex<First>) {
    let Some(git) = git else {
        let mut first = first.lock().unwrap();
        if first.said.is_empty() && !first.loud {
            let _ = first.git.kill();
            std::process::exit(0);
        }
        return;
    };
    let Some((mut out, mut git, voice)) = start(git) else {
        return;
    };
    let (mut data, mut same) = (vec![0; 64 << 10], 0);
    let rest = loop {
        let Some((from, read)) = voice.next(&mut data) else {
            continue;
        };
        let mut first = first.lock().unwrap();
        let said = &first.said[same..];
        let both = read.min(said.len());
        let good = from == 0 && !first.loud && first.said.len() < KEPT;
        // Its end is the end of the answer only when it has all of it, too.
        let mut whole = || said.is_empty() && git.wait().is_ok_and(|end| end.success());
        if !good || data[..both] != said[..both] || read == 0 && !whole() {
            let _ = git.kill();
            return;
        }
        same += both;
        if both < read || read == 0 {
            first.over = true;
            let _ = first.git.kill();
            break both..read;
        }
    };
    write(&mut out, &data[rest], &mut git);
    loop {
        match voice.next(&mut data) {
            None if crate::caller::unread() => {
                let _ = git.kill();
                std::process::exit(0);
            }
            None => {}
            Some((_, 0)) => end(&mut git),
            Some((0, read)) => write(&mut out, &data[..read], &mut git),
            Some((_, read)) => {
                let _ = std::io::stderr().write_all(&data[..read]);
            }
        }
    }
}

/// What a Git writes, and its messages. That is one pipe when both go to the same place, so that
/// their order stays.
struct Voice(Vec<PipeReader>);

impl Voice {
    /// The next bytes, and from which pipe they come. No bytes are the end of all, and None is
    /// nothing yet.
    fn next(&self, data: &mut [u8]) -> Option<(usize, usize)> {
        let ask = |pipe: &PipeReader| libc::pollfd {
            fd: pipe.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let mut pipes: Vec<_> = self.0.iter().map(ask).collect();
        while pipes.iter().any(|pipe| pipe.fd >= 0) {
            // SAFETY: the list is valid, and entries below zero are left out.
            if unsafe { libc::poll(pipes.as_mut_ptr(), pipes.len() as _, LOOK) } <= 0 {
                return None;
            }
            for (i, pipe) in pipes
                .iter_mut()
                .enumerate()
                .filter(|(_, pipe)| pipe.revents != 0)
            {
                match (&self.0[i]).read(data) {
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Ok(read @ 1..) => return Some((i, read)),
                    _ => pipe.fd = -1,
                }
            }
        }
        Some((0, 0))
    }
}

/// Starts a Git, and returns where its answer goes.
fn start(mut git: Command) -> Option<(File, Child, Voice)> {
    let out = File::from(std::io::stdout().as_fd().try_clone_to_owned().ok()?);
    let messages = File::from(std::io::stderr().as_fd().try_clone_to_owned().ok()?);
    let place = |file: &File| file.metadata().ok().map(|file| (file.dev(), file.ino()));
    let (from, to) = std::io::pipe().ok()?;
    let mut voice = vec![from];
    // Not everything has a number.
    git.stderr(
        if place(&out)? == place(&messages)? && place(&out)?.1 != 0 {
            to.try_clone().ok()?
        } else {
            let (from, to) = std::io::pipe().ok()?;
            voice.push(from);
            to
        },
    );
    Some((out, git.stdout(to).spawn().ok()?, Voice(voice)))
}

/// Writes all of it, or ends as Git ends then.
fn write(out: &mut File, mut data: &[u8], git: &mut Child) {
    while !data.is_empty() {
        match out.write(data) {
            Ok(written) => data = &data[written..],
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => {
                let _ = git.kill();
                // A closed pipe ends this program, and for another error there is a message.
                crate::caller::written(data);
                std::process::exit(128);
            }
        }
    }
}

fn end(git: &mut Child) -> ! {
    let code = git
        .wait()
        .ok()
        .and_then(|end| end.code().or(end.signal().map(|n| 128 + n)));
    std::process::exit(code.unwrap_or(128))
}
