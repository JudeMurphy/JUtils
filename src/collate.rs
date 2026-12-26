//! Collation of the caller's UTF-8 locale, without changing the process locale.
use crate::records;
use std::cmp::Ordering;

pub(crate) struct Collator {
    // C.UTF-8 orders text by its bytes.
    locale: Option<Locale>,
}

struct Locale(libc::locale_t);

// SAFETY: the locale is never modified after its creation and is freed once.
unsafe impl Sync for Locale {}

unsafe extern "C" {
    fn strcoll_l(
        a: *const libc::c_char,
        b: *const libc::c_char,
        locale: libc::locale_t,
    ) -> libc::c_int;
}

impl Collator {
    pub(crate) fn new() -> Option<Self> {
        if !records::utf8_locale() {
            return None;
        }
        let name = ["LC_ALL", "LC_COLLATE", "LANG"]
            .iter()
            .filter_map(std::env::var_os)
            .find(|name| !name.is_empty())?;
        if name == "C.UTF-8" {
            return Some(Self { locale: None });
        }
        if name != "en_US.UTF-8" {
            return None;
        }
        // SAFETY: the name is terminated and no base locale is given.
        let locale = unsafe {
            libc::newlocale(
                libc::LC_ALL_MASK,
                c"en_US.UTF-8".as_ptr(),
                std::ptr::null_mut(),
            )
        };
        (!locale.is_null()).then_some(Self {
            locale: Some(Locale(locale)),
        })
    }

    /// Whether these lines have one certain order. macOS has no weight for most
    /// symbols and scripts. Its comparisons then contradict each other, and the
    /// result depends on the steps of the native sort.
    pub(crate) fn certain(&self, text: &[u8]) -> bool {
        if self.locale.is_none() {
            return std::str::from_utf8(text).is_ok();
        }
        let mut letter = false;
        text.iter().all(|&b| {
            if std::mem::take(&mut letter) {
                // U+00C0 to U+00FF without the two signs among the letters.
                return matches!(b, 0x80..=0xbf) && b != 0x97 && b != 0xb7;
            }
            letter = b == 0xc3;
            letter || matches!(b, b'\t'..=b'\r' | b' '..=b'~')
        }) && !letter
    }

    /// Compare two texts that each end with their only NUL.
    pub(crate) fn compare(&self, a: &[u8], b: &[u8]) -> Ordering {
        assert!(a.ends_with(b"\0") && b.ends_with(b"\0"));
        if a == b {
            return Ordering::Equal;
        }
        let Some(locale) = &self.locale else {
            return a.cmp(b);
        };
        // SAFETY: both texts are terminated and the locale is alive.
        unsafe { strcoll_l(a.as_ptr().cast(), b.as_ptr().cast(), locale.0) }.cmp(&0)
    }

    // Different texts can be equal in a collation. The tools do not agree on
    // their order then, so None leaves them to the host.
    pub(crate) fn order(&self, a: &[u8], b: &[u8]) -> Option<Ordering> {
        if a == b {
            return Some(Ordering::Equal);
        }
        let order = self.compare(&[a, b"\0"].concat(), &[b, b"\0"].concat());
        (order != Ordering::Equal).then_some(order)
    }

    /// Sort distinct texts whose order is certain and return their positions.
    pub(crate) fn sorted(&self, texts: &[&[u8]]) -> Vec<usize> {
        let texts: Vec<_> = texts
            .iter()
            .map(|text| [text, &b"\0"[..]].concat())
            .collect();
        let mut order: Vec<_> = (0..texts.len()).collect();
        order.sort_by(|&a, &b| self.compare(&texts[a], &texts[b]));
        order
    }
}

impl Drop for Locale {
    fn drop(&mut self) {
        // SAFETY: new created this locale and nothing else refers to it.
        unsafe { libc::freelocale(self.0) };
    }
}

#[cfg(target_os = "macos")]
#[test]
fn only_text_with_macos_weights_has_a_certain_order() {
    let name = c"en_US.UTF-8".as_ptr();
    // SAFETY: the name is terminated and no base locale is given.
    let locale = unsafe { libc::newlocale(libc::LC_ALL_MASK, name, std::ptr::null_mut()) };
    let collator = Collator {
        locale: Some(Locale(locale)),
    };
    for text in ["", "a B\tc\r\n", "~ \u{b}\u{c}", "Ünï çé ÿ À"] {
        assert!(collator.certain(text.as_bytes()), "{text:?}");
    }
    for text in [
        "π", "🙂", "a—b", "×", "÷", "\u{a0}", "e\u{301}", "\u{1a}", "\u{7f}", "ı",
    ] {
        assert!(!collator.certain(text.as_bytes()), "{text:?}");
    }
    assert!(
        !collator.certain(b"\xc3") && !collator.certain(b"\xc3a") && !collator.certain(b"\xe9")
    );
    // The reason for the rule: macOS calls the first two texts equal to the third.
    let order = |a: &str, b: &str| collator.compare(a.as_bytes(), b.as_bytes());
    assert_eq!(order("\t\0", "\t\t\0"), Ordering::Less);
    assert_eq!(order("\t\t\0", "\t\t🙂\0"), Ordering::Equal);
    assert_eq!(order("\t\0", "\t\t🙂\0"), Ordering::Greater);
}
