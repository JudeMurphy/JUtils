//! JCore's private, read-only C ABI. Share explicitly inside one host permission domain.
use super::{Buffer, FRAME, Session, failure};
use std::{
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
    if !crate::files::standard_mode() {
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
    let reply = if !valid || !crate::files::standard_mode() {
        failure("JCore working directory or mode changed, open a new session")
    } else if bytes.len() > FRAME {
        failure("request exceeds 64 KiB")
    } else if let Ok(value) = serde_json::from_slice(bytes) {
        host.session.request(&value, &mut host.buffer)
    } else {
        failure("invalid JSON")
    };
    reply_bytes(&reply)
        .and_then(|bytes| CString::new(bytes).ok())
        .map_or(ptr::null_mut(), CString::into_raw)
}

fn reply_bytes(reply: &serde_json::Value) -> Option<Vec<u8>> {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    if let Some(bytes) = large_reads(reply) {
        return Some(bytes);
    }
    serde_json::to_vec(reply).ok()
}

// Match the compact serializer only for plain read replies. Leave errors,
// context, extra fields and any extensions to serde_json.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn large_reads(reply: &serde_json::Value) -> Option<Vec<u8>> {
    use std::io::Write;
    fn large(row: &serde_json::Value) -> Option<(&'static str, &str, u64)> {
        let row = row.as_object().filter(|obj| obj.len() == 2)?;
        let status = row.get("status")?.as_u64()?;
        let (key, text) = match row.get("out") {
            Some(value) => ("out", value.as_str()?),
            None => ("out_hex", row.get("out_hex")?.as_str()?),
        };
        if text.len() < 512 {
            return None;
        }
        Some((key, text, status))
    }

    let fields = reply.as_object().filter(|o| o.len() == 2)?;
    let rows = fields.get("results")?.as_array()?;
    let (_, first, _) = rows.iter().find_map(large)?;
    let mut buf = Vec::with_capacity(first.len() + first.len() / 16 + 96);
    buf.extend_from_slice(br#"{"id":"#);
    serde_json::to_writer(&mut buf, fields.get("id")?).ok()?;
    buf.extend_from_slice(br#","results":["#);
    for (i, row) in rows.iter().enumerate() {
        if i != 0 {
            buf.push(b',');
        }
        if let Some((key, text, status)) = large(row) {
            write!(buf, r#"{{"{key}":"#).ok()?;
            quoted(&mut buf, text).ok()?;
            write!(buf, r#","status":{status}}}"#).ok()?;
        } else {
            // A short result or diagnostic must not restart a large reply.
            serde_json::to_writer(&mut buf, row).ok()?;
        }
    }
    buf.extend_from_slice(b"]}");
    Some(buf)
}

// Keep this short-escape encoder in sync with JTerm Tools/Jobs.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn dense_prefix(frame: &mut Vec<u8>, bytes: &[u8]) -> usize {
    use std::arch::aarch64::*;
    // Each bit selects the backslash before the corresponding byte.
    static SHUFFLE: [[u8; 16]; 256] = {
        let mut table = [[0; 16]; 256];
        let mut mask = 0;
        while mask < 256 {
            let mut n = 0;
            let mut i = 0;
            while i < 8 {
                if mask >> i & 1 != 0 {
                    table[mask][n] = 2 * i;
                    n += 1;
                }
                table[mask][n] = 2 * i + 1;
                n += 1;
                i += 1;
            }
            mask += 1;
        }
        table
    };
    let mut used = 0;
    // Each half block emits 8..16 bytes. A full-width store always fits
    // in the worst-case space for the remaining input.
    // Allow for wider IDs and offsets on later frames in the same buffer.
    frame.reserve((bytes.len() * 2).saturating_add(128usize.saturating_sub(frame.len())));
    let mut end = frame.len();
    // SAFETY: NEON is standard on Apple Silicon. Each load has 16 valid
    // bytes and both shuffle indices are eight-bit masks. The stores
    // initialize every byte through end before updating the Vec length.
    unsafe {
        let weights = vld1q_u8([1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128].as_ptr());
        let codes = vld1q_u8(b"\0\0\0\0\0\0\0\0btn\0fr\0\0".as_ptr());
        let slash = vdupq_n_u8(b'\\');
        for block in bytes.chunks_exact(16) {
            let v = vld1q_u8(block.as_ptr());
            let control = vcltq_u8(v, vdupq_n_u8(32));
            let mapped = vbslq_u8(control, vqtbl1q_u8(codes, v), v);
            // Leave six-byte escapes to the general path.
            if vminvq_u8(mapped) == 0 {
                break;
            }
            let special = vorrq_u8(
                control,
                vorrq_u8(vceqq_u8(v, slash), vceqq_u8(v, vdupq_n_u8(b'"'))),
            );
            let bits = vandq_u8(special, weights);
            for (mask, pairs) in [
                (vaddv_u8(vget_low_u8(bits)), vzip1q_u8(slash, mapped)),
                (vaddv_u8(vget_high_u8(bits)), vzip2q_u8(slash, mapped)),
            ] {
                let indices = vld1q_u8(SHUFFLE[mask as usize].as_ptr());
                vst1q_u8(frame.as_mut_ptr().add(end), vqtbl1q_u8(pairs, indices));
                end += 8 + mask.count_ones() as usize;
            }
            used += 16;
        }
        frame.set_len(end);
    }
    used
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn quoted(frame: &mut Vec<u8>, text: &str) -> std::io::Result<()> {
    if text.len() >= 16 {
        use serde_json::ser::{CharEscape, CompactFormatter, Formatter};
        use std::arch::aarch64::*;
        frame.push(b'"');
        let bytes = text.as_bytes();
        let mut start = if bytes
            .iter()
            .take(32)
            .filter(|&&b| b < 32 || matches!(b, b'"' | b'\\'))
            .count()
            >= 5
        {
            dense_prefix(frame, bytes)
        } else {
            0
        };
        for i in (start..bytes.len()).step_by(16) {
            // Overlap the final block and ignore escapes already emitted.
            let base = i.min(bytes.len() - 16);
            let block = &bytes[base..];
            // SAFETY: Each block has 16 bytes. NEON is standard on Apple Silicon.
            let mut mask = unsafe {
                let v = vld1q_u8(block.as_ptr());
                let special = vorrq_u8(
                    vceqq_u8(v, vdupq_n_u8(b'"')),
                    vceqq_u8(v, vdupq_n_u8(b'\\')),
                );
                let hits = vorrq_u8(special, vcltq_u8(v, vdupq_n_u8(32)));
                // Narrow each pair of bytes to a pair of nibbles.
                vget_lane_u64::<0>(vreinterpret_u64_u8(vshrn_n_u16::<4>(vreinterpretq_u16_u8(
                    hits,
                ))))
            };
            mask &= 0x1111_1111_1111_1111;
            while mask != 0 {
                let at = base + mask.trailing_zeros() as usize / 4;
                mask &= mask - 1;
                if at < start {
                    continue;
                }
                if at != start {
                    if at - start < 16 && start <= bytes.len() - 16 {
                        let end = frame.len() + (at - start);
                        frame.extend_from_slice(&bytes[start..start + 16]);
                        frame.truncate(end);
                    } else {
                        frame.extend_from_slice(&bytes[start..at]);
                    }
                }
                if bytes[at] == 0 {
                    frame.extend_from_slice(br"\u0000");
                    start = at + 1;
                    continue;
                }
                let escape = match bytes[at] {
                    b'"' => CharEscape::Quote,
                    b'\\' => CharEscape::ReverseSolidus,
                    b'\n' => CharEscape::LineFeed,
                    b'\t' => CharEscape::Tab,
                    b'\r' => CharEscape::CarriageReturn,
                    8 => CharEscape::Backspace,
                    12 => CharEscape::FormFeed,
                    b => CharEscape::AsciiControl(b),
                };
                CompactFormatter.write_char_escape(frame, escape)?;
                start = at + 1;
            }
        }
        frame.extend_from_slice(&bytes[start..]);
        frame.push(b'"');
        return Ok(());
    }
    Ok(serde_json::to_writer(frame, text)?)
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
    use std::env;

    #[test]
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    fn dense_replies_match_serde_json() {
        for mask in 0..256 {
            let mut text = "\n".repeat(512);
            for i in 0..32 {
                text.push(if mask & (1 << (i % 8)) == 0 {
                    'x'
                } else {
                    ['\n', '"', '\\', '\r', '\t', '\x08', '\x0c'][i % 7]
                });
            }
            text.push_str("東京\0tail\x01\n");
            let reply = json!({"id":42,"results":[{"out":text,"status":0}]});
            assert_eq!(
                large_reads(&reply).unwrap(),
                serde_json::to_vec(&reply).unwrap()
            );
        }
    }

    #[test]
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    fn large_read_frames_match_serde_json() {
        for tail in 0..16 {
            let mut text = "x".repeat(512 + tail);
            text.extend((0..=127).map(char::from));
            text.push_str("東京🧱\\\"\n");
            let mut reply = json!({"id":"a\0\nλ","results":[
                {"out":text,"status":0},{"out_hex":"00ff".repeat(200),"status":1}
            ]});
            assert_eq!(
                large_reads(&reply).unwrap(),
                serde_json::to_vec(&reply).unwrap()
            );
            for row in [
                json!({"out":"small","status":0}),
                json!({"error":"failed","status":2}),
                json!({"out":"Y".repeat(600),"status":0,"extra":true}),
            ] {
                reply["results"][1] = row;
                assert_eq!(
                    large_reads(&reply).unwrap(),
                    serde_json::to_vec(&reply).unwrap()
                );
            }
        }
        let reply = json!({"id":null,"results":[{"out":"x".repeat(511),"status":0}]});
        assert!(large_reads(&reply).is_none());
    }

    #[test]
    fn shared_handles_revalidate_and_outlive_owner() {
        let dir = tempfile::tempdir_in("target").unwrap();
        let path = dir
            .path()
            .strip_prefix(env::current_dir().unwrap())
            .unwrap_or(dir.path());
        let file = path.join("entry.rs");
        fs::write(&file, "fn entry() { old(); }").unwrap();
        let q = json!({"id":"a\0\nλ","reads":[["understand",path,"entry"],["git","status"]]});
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
                assert_eq!(reply["id"], q["id"]);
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
