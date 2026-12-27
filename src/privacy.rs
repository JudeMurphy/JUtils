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
