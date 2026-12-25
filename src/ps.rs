//! Numeric fields from one kernel snapshot. Other users and formats stay with ps.
use crate::files::{Outcome, number};
use std::io::Write;

pub fn run(args: &[&str], out: &mut impl Write) -> Outcome {
    let (pid, format) = match args {
        ["-p", id, "-o", fields] | ["-o", fields, "-p", id] => (*id, *fields),
        _ => return None,
    };
    let id = number(pid)?;
    if id > 99_999 || pid.starts_with('0') || format.len() > 32 {
        return None;
    }
    let header = !format.ends_with('=');
    let mut fields = [""; 5];
    let mut n = 0;
    for field in format.split(',') {
        let field = if header {
            field
        } else {
            field.strip_suffix('=')?
        };
        *fields.get_mut(n)? = match field {
            "pid" => "PID",
            "ppid" => "PPID",
            "pgid" => "PGID",
            "uid" => "UID",
            "gid" => "GID",
            _ => return None,
        };
        n += 1;
    }
    let mut result = std::mem::MaybeUninit::<libc::proc_bsdshortinfo>::uninit();
    let size = size_of::<libc::proc_bsdshortinfo>() as i32;
    // SAFETY: this flavor writes one short BSD record. Never inspect a short reply.
    let info = unsafe {
        if libc::proc_pidinfo(
            id as i32,
            libc::PROC_PIDT_SHORTBSDINFO,
            0,
            result.as_mut_ptr().cast(),
            size,
        ) != size
        {
            return None;
        }
        result.assume_init()
    };
    // SAFETY: getuid has no preconditions.
    if info.pbsi_pid != id as u32
        || info.pbsi_status == libc::SZOMB
        || info.pbsi_uid != unsafe { libc::getuid() }
        || info.pbsi_ruid != info.pbsi_uid
        || info.pbsi_rgid != info.pbsi_gid
        || (info.pbsi_uid > 99_999 && fields.contains(&"UID"))
        || (info.pbsi_gid > 99_999 && fields.contains(&"GID"))
    {
        return None;
    }
    Some((|| {
        if header {
            for (i, field) in fields[..n].iter().enumerate() {
                if i != 0 {
                    out.write_all(b" ")?;
                }
                write!(out, "{field:>5}")?;
            }
            writeln!(out)?;
        }
        for (i, field) in fields[..n].iter().enumerate() {
            if i != 0 {
                out.write_all(b" ")?;
            }
            let value = match *field {
                "PID" => info.pbsi_pid,
                "PPID" => info.pbsi_ppid,
                "PGID" => info.pbsi_pgid,
                "UID" => info.pbsi_uid,
                _ => info.pbsi_gid,
            };
            write!(out, "{value:5}")?;
        }
        writeln!(out)?;
        Ok(0)
    })())
}
