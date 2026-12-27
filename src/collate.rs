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
        match name.to_str()? {
            "C.UTF-8" => Some(Self { locale: None }),
            "en_US.UTF-8" => Self::english(),
            _ => None,
        }
    }

    pub(crate) fn english() -> Option<Self> {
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

    /// Whether macOS orders these lines without contradictions. It has no weight
    /// for most symbols and scripts. Next to tabs their comparisons contradict
    /// each other, and the result depends on the steps of the native sort.
    /// Different lines can still compare as equal.
    pub(crate) fn certain(&self, text: &[u8]) -> bool {
        self.classes(text)
            .is_some_and(|[wide, space]| !(wide && space))
    }

    /// Whether the text has characters without a weight, and tabs. Parts of one
    /// input can be read on their own. None means that the order is not certain.
    pub(crate) fn classes(&self, text: &[u8]) -> Option<[bool; 2]> {
        std::str::from_utf8(text).ok()?;
        let (mut wide, mut space, mut last) = (false, false, 0);
        if self.locale.is_none() {
            return Some([wide, space]);
        }
        for part in text.chunks(64) {
            // Most text is printable ASCII, which needs no closer look.
            if part.iter().fold(true, |plain, &b| {
                plain & (b.wrapping_sub(b' ') < 95 || b == b'\n')
            }) {
                continue;
            }
            for &b in part {
                match b {
                    b'\n' | b'\r' | b' '..=b'~' => {}
                    b'\t' | 0xb | 0xc => space = true,
                    0..=0x7f => return None,
                    // The control characters from U+0080 to U+009F.
                    0x80..=0x9f if last == 0xc2 => return None,
                    // U+00C0 to U+00FF without the two signs among the letters.
                    0xc3 => {}
                    0x80..=0xbf if last == 0xc3 && b != 0x97 && b != 0xb7 => {}
                    _ => wide = true,
                }
                last = b;
            }
        }
        Some([wide, space])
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
    /// None means that two of them compare as equal.
    pub(crate) fn sorted(&self, texts: &[&[u8]]) -> Option<Vec<usize>> {
        let texts: Vec<_> = texts
            .iter()
            .map(|text| [text, &b"\0"[..]].concat())
            .collect();
        let mut order: Vec<_> = (0..texts.len()).collect();
        order.sort_by(|&a, &b| self.compare(&texts[a], &texts[b]));
        order
            .windows(2)
            .all(|pair| self.compare(&texts[pair[0]], &texts[pair[1]]).is_ne())
            .then_some(order)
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
    for text in [
        "",
        "a B\tc\r\n",
        "~ \u{b}\u{c}",
        "Ünï\tçé ÿ À",
        "a—b × π🙂 e\u{301}\r\n",
    ] {
        assert!(collator.certain(text.as_bytes()), "{text:?}");
    }
    for text in [
        "π\t",
        "\t🙂",
        "a\u{b}—b",
        "\t×",
        "÷\t",
        "\u{a0}\t",
        "\u{1a}",
        "\u{7f}",
        "\u{85}",
    ] {
        assert!(!collator.certain(text.as_bytes()), "{text:?}");
    }
    for bytes in [&b"\xc3"[..], b"\xc3a", b"\xe9", b"a\0"] {
        assert!(!collator.certain(bytes), "{bytes:?}");
    }
    let sorted = |texts: &[&str]| {
        collator.sorted(&texts.iter().map(|text| text.as_bytes()).collect::<Vec<_>>())
    };
    assert_eq!(sorted(&["B", "a", "π", "A"]), Some(vec![2, 1, 3, 0]));
    assert_eq!(sorted(&["π", "a", "🙂"]), None);
    // The reason for the rule: macOS calls the first two texts equal to the third.
    let order = |a: &str, b: &str| collator.compare(a.as_bytes(), b.as_bytes());
    assert_eq!(order("\t\0", "\t\t\0"), Ordering::Less);
    assert_eq!(order("\t\t\0", "\t\t🙂\0"), Ordering::Equal);
    assert_eq!(order("\t\0", "\t\t🙂\0"), Ordering::Greater);
}
