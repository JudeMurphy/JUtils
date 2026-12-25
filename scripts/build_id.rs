//! Derive a reproducible LC_UUID for a thin, unsigned Mach-O before codesigning.
use std::{env, fs, io, path::Path};

unsafe extern "C" {
    fn CC_SHA256(data: *const u8, size: u32, digest: *mut u8) -> *mut u8;
}

fn patch(data: &mut [u8]) -> io::Result<()> {
    let invalid = || io::Error::other("expected an unsigned 64-bit Mach-O with one LC_UUID");
    let word = |offset: usize| u32::from_le_bytes(data[offset..offset + 4].try_into().unwrap());
    if data.len() < 32 || data.len() > u32::MAX as usize || word(0) != 0xfeed_facf {
        return Err(invalid());
    }
    let end = 32 + word(20) as usize;
    let mut pos = 32;
    let mut uuid = None;
    for _ in 0..word(16) {
        if end > data.len() || pos + 8 > end {
            return Err(invalid());
        }
        let len = word(pos + 4) as usize;
        if len < 8 || pos + len > end {
            return Err(invalid());
        }
        match word(pos) {
            0x1d => return Err(invalid()), // LC_CODE_SIGNATURE
            0x1b if len == 24 && uuid.is_none() => uuid = Some(pos + 8..pos + len),
            0x1b => return Err(invalid()),
            _ => (),
        }
        pos += len;
    }
    if pos != end {
        return Err(invalid());
    }
    let range = uuid.ok_or_else(invalid)?;
    data[range.clone()].fill(0);
    let mut digest = [0; 32];
    // SAFETY: length fits CC_LONG and CommonCrypto writes exactly 32 bytes.
    if unsafe { CC_SHA256(data.as_ptr(), data.len() as u32, digest.as_mut_ptr()) }.is_null() {
        return Err(io::Error::other("CC_SHA256 failed"));
    }
    digest[6] = (digest[6] & 0x0f) | 0x40;
    digest[8] = (digest[8] & 0x3f) | 0x80;
    data[range].copy_from_slice(&digest[..16]);
    Ok(())
}

fn main() -> io::Result<()> {
    let paths = env::args_os().skip(1);
    if paths.len() == 0 {
        return Err(io::Error::other("usage: build-id BINARY ..."));
    }
    for path in paths {
        let path = Path::new(&path);
        let mut data = fs::read(path)?;
        patch(&mut data)?;
        fs::write(path, data)?;
    }
    Ok(())
}

#[test]
fn uuid_is_stable_and_signed_or_malformed_inputs_are_rejected() {
    let mut data = [0u8; 56];
    data[0..4].copy_from_slice(&0xfeed_facfu32.to_le_bytes());
    data[16] = 1;
    data[20] = 24;
    data[32] = 0x1b;
    data[36] = 24;
    for len in 0..data.len() {
        assert!(patch(&mut data[..len]).is_err());
    }
    patch(&mut data).unwrap();
    let first = data;
    assert_eq!(first[46] >> 4, 4);
    assert_eq!(first[48] >> 6, 2);
    patch(&mut data).unwrap();
    assert_eq!(data, first);
    let mut signed = data.to_vec();
    signed.extend_from_slice(&[0x1d, 0, 0, 0, 8, 0, 0, 0]);
    signed[16] = 2;
    signed[20] = 32;
    let original = signed.clone();
    assert!(patch(&mut signed).is_err());
    assert_eq!(signed, original);
}
