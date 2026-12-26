//! CommonCrypto streaming SHA-256 for regular files.
use std::io::{self, Read, Write};

// CommonDigest.h defines CC_SHA256_CTX as count[2], hash[8] and wbuf[16].
#[repr(C)]
struct Context {
    count: [u32; 2],
    hash: [u32; 8],
    wbuf: [u32; 16],
}

unsafe extern "C" {
    fn CC_SHA256_Init(ctx: *mut Context) -> i32;
    fn CC_SHA256_Update(ctx: *mut Context, data: *const u8, len: u32) -> i32;
    fn CC_SHA256_Final(digest: *mut u8, ctx: *mut Context) -> i32;
}

fn sum(input: impl Read, path: &str, out: &mut impl Write) -> io::Result<u8> {
    let mut ctx = std::mem::MaybeUninit::<Context>::uninit();
    let mut digest = [0; 32];
    let check = |rc| match rc {
        1 => Ok(()),
        _ => Err(io::Error::other("CommonCrypto SHA-256 failed")),
    };
    // SAFETY: Init prepares the context. Update borrows at most one 128 KiB
    // block per call. Final writes exactly 32 bytes to the local digest.
    unsafe {
        check(CC_SHA256_Init(ctx.as_mut_ptr()))?;
        crate::files::blocks(input, |b| {
            check(CC_SHA256_Update(
                ctx.as_mut_ptr(),
                b.as_ptr(),
                b.len() as u32,
            ))
        })?;
        check(CC_SHA256_Final(digest.as_mut_ptr(), ctx.as_mut_ptr()))?;
    }
    let escaped = path.contains(['\\', '\n']);
    if escaped {
        out.write_all(b"\\")?;
    }
    for byte in digest {
        write!(out, "{byte:02x}")?;
    }
    if escaped {
        writeln!(out, "  {}", path.replace('\\', "\\\\").replace('\n', "\\n"))?;
    } else {
        writeln!(out, "  {path}")?;
    }
    Ok(0)
}

pub(crate) fn run(
    cwd: &std::path::Path,
    args: &[&str],
    out: &mut impl Write,
) -> crate::files::Outcome {
    let ["-a", "256", paths @ ..] = args else {
        return None;
    };
    if !(1..=64).contains(&paths.len()) {
        return None;
    }
    // Open every input before publishing a digest. Late errors delegate the whole command.
    let mut files = Vec::with_capacity(paths.len());
    for &name in paths {
        if name.is_empty() || name.starts_with(['-', '+']) {
            return None;
        }
        files.push(crate::files::regular(cwd.join(name).to_str()?)?);
    }
    for (input, name) in files.into_iter().zip(paths) {
        if let Err(e) = sum(input, name, out) {
            return Some(Err(e));
        }
    }
    Some(Ok(0))
}
