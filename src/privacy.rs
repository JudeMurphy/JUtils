//! Match whole path components, including directories, before traversing them.
pub(crate) const EXACT: &[&str] = &[
    ".git",
    ".ssh",
    "keys",
    "id_rsa",
    "id_ed25519",
    "credentials.json",
    "secrets.json",
];
pub(crate) const PREFIX: &[&str] = &[".env", ".tabl_runtime_env"];
pub(crate) const SUFFIX: &[&str] = &[
    ".p8",
    ".pem",
    ".key",
    ".p12",
    ".pfx",
    ".keystore",
    ".jks",
    ".mobileprovision",
];

pub(crate) fn component(name: &[u8]) -> bool {
    if name.is_ascii() {
        return listed(name);
    }
    // macOS opens `.ssh` also as `.\u{df}h`, and HFS+ passes over a few signs in a name.
    let plain: String = String::from_utf8_lossy(name)
        .chars()
        .filter(|c| {
            !matches!(c, '\u{200c}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{206a}'..='\u{206f}' | '\u{feff}')
        })
        .flat_map(char::to_lowercase)
        .flat_map(char::to_uppercase)
        .collect();
    listed(plain.as_bytes())
}

fn listed(name: &[u8]) -> bool {
    EXACT
        .iter()
        .any(|s| name.eq_ignore_ascii_case(s.as_bytes()))
        || (name.starts_with(b".")
            && PREFIX.iter().any(|s| {
                name.get(..s.len())
                    .is_some_and(|p| p.eq_ignore_ascii_case(s.as_bytes()))
            }))
        || memchr::memrchr(b'.', name).is_some_and(|dot| {
            SUFFIX
                .iter()
                .any(|s| name[dot..].eq_ignore_ascii_case(s.as_bytes()))
        })
}

pub(crate) fn private(path: &str) -> bool {
    path.as_bytes().split(|&b| b == b'/').any(component)
}

#[test]
fn a_name_that_opens_a_private_file_is_private() {
    let private = "\u{212a}eys .s\u{17f}h .\u{df}H/a .\u{1e9e}h id_r\u{17f}a x.key\u{fb05}ore x.\u{212a}EY \
        x.key\u{fb06}ore .g\u{200c}it .\u{202e}env.local \u{feff}secrets.json a/x.\u{206a}pem";
    for path in private.split(' ') {
        assert!(self::private(path), "{path:?}");
    }
    for path in "Stra\u{df}e.md \u{212a}ey ke\u{301}ys .\u{e9}nv \u{fb01}le.keys".split(' ') {
        assert!(!self::private(path), "{path:?}");
    }
    assert!(!component(b".\xffssh"));
}
