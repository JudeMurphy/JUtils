//! JCore's private, read-only C ABI. Share explicitly inside one host permission domain.
use super::{Buffer, FRAME, Session, failure};
use std::{
    env,
    ffi::{CStr, CString, c_char},
    fs::{self, File},
    os::unix::fs::MetadataExt,
    ptr,
    sync::Arc,
};

pub struct Handle {
    session: Arc<Session>,
    directory: Arc<File>,
    buffer: Buffer,
}

#[unsafe(no_mangle)]
pub extern "C" fn jcore_open_v1() -> *mut Handle {
    let Ok(directory) = File::open(".") else {
        return ptr::null_mut();
    };
    if env::var_os("COMMAND_MODE").is_some() {
        return ptr::null_mut();
    }
    Box::into_raw(Box::new(Handle {
        session: Arc::new(Session::new(Some(1), None)),
        directory: Arc::new(directory),
        buffer: Buffer::default(),
    }))
}

/// # Safety
/// Pass a valid idle handle. All borrowers must have the same cwd, privileges and approvals.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn jcore_share_v1(handle: *const Handle) -> *mut Handle {
    let Some(host) = (unsafe { handle.as_ref() }) else {
        return ptr::null_mut();
    };
    Box::into_raw(Box::new(Handle {
        session: host.session.clone(),
        directory: host.directory.clone(),
        buffer: Buffer::default(),
    }))
}

/// # Safety
/// The host must keep cwd and credentials fixed throughout the call. Pass a live,
/// exclusive handle and a NUL-terminated request. Release the response with jcore_free_v1.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn jcore_read_v1(handle: *mut Handle, request: *const c_char) -> *mut c_char {
    let Some(host) = (unsafe { handle.as_mut() }) else {
        return ptr::null_mut();
    };
    if request.is_null() {
        return ptr::null_mut();
    }
    let bytes = unsafe { CStr::from_ptr(request) }.to_bytes();
    let valid = matches!((host.directory.metadata(),fs::metadata(".")),
        (Ok(a),Ok(b)) if a.dev()==b.dev() && a.ino()==b.ino());
    let reply = if !valid || env::var_os("COMMAND_MODE").is_some() {
        failure("JCore working directory or mode changed, open a new session")
    } else if bytes.len() > FRAME {
        failure("request exceeds 64 KiB")
    } else if let Ok(value) = serde_json::from_slice(bytes) {
        host.session.request(&value, &mut host.buffer)
    } else {
        failure("invalid JSON")
    };
    CString::new(reply.to_string()).map_or(ptr::null_mut(), CString::into_raw)
}

/// # Safety
/// Pass only a response pointer from this library, exactly once, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn jcore_free_v1(response: *mut c_char) {
    if !response.is_null() {
        drop(unsafe { CString::from_raw(response) });
    }
}

/// # Safety
/// Pass only a live, idle handle from this library, exactly once, or null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn jcore_close_v1(handle: *mut Handle) {
    if !handle.is_null() {
        drop(unsafe { Box::from_raw(handle) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn shared_handles_revalidate_and_outlive_owner() {
        let dir = tempfile::tempdir_in("target").unwrap();
        let path = dir
            .path()
            .strip_prefix(env::current_dir().unwrap())
            .unwrap_or(dir.path());
        let file = path.join("entry.rs");
        fs::write(&file, "fn entry() { old(); }").unwrap();
        let q = json!({"id":1,"reads":[["understand",path,"entry"],["git","status"]]});
        let request = CString::new(q.to_string()).unwrap();
        // SAFETY: handles and responses are used serially, once per allocation.
        unsafe {
            let a = jcore_open_v1();
            assert!(!a.is_null());
            let b = jcore_share_v1(a);
            assert!(!b.is_null());
            let read = |h| {
                let raw = jcore_read_v1(h, request.as_ptr());
                assert!(!raw.is_null());
                let reply: Value = serde_json::from_slice(CStr::from_ptr(raw).to_bytes()).unwrap();
                jcore_free_v1(raw);
                assert_eq!(reply["results"][1]["status"], 2);
                reply["results"][0]["context"].clone()
            };
            assert_eq!(read(a)["index"]["parsed"], 1);
            assert_eq!(read(b)["index"]["parsed"], 0);
            jcore_close_v1(a);
            fs::write(&file, "fn entry() { new(); }").unwrap();
            let after = read(b);
            assert_eq!(after["index"]["parsed"], 1);
            assert_eq!(after["dependencies"][0]["name"], "new");
            jcore_close_v1(b);
        }
    }
}
