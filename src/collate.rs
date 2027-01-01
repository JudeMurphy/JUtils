//! Collation of the caller's UTF-8 locale, without changing the process locale.
use crate::records;
use std::{cmp::Ordering, sync::OnceLock};

pub(crate) struct Collator {
    // C.UTF-8 orders text by its bytes.
    english: Option<English>,
}

struct English {
    ranks: Option<Ranks>,
    locale: OnceLock<Option<Locale>>,
}

struct Locale(libc::locale_t);

// SAFETY: the locale is never modified after its creation and is freed once.
unsafe impl Send for Locale {}
// SAFETY: as above.
unsafe impl Sync for Locale {}

/// The order macOS gives to printable ASCII in English. It compares the places of
/// the characters here, where both cases of a letter share one. If all are equal,
/// the first letter with another case decides, and the small one comes first.
const PLAIN: &[u8] = b" _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$0123456789abcdefghijklmnopqrstuvwxyz";
/// Checksum of the table of macOS that was compared with this order. With another
/// table macOS is asked for every comparison.
const KNOWN: u64 = 0x26b0_b95e_1cb5_36cb;

pub(crate) struct Ranks([u8; 256]);

impl Ranks {
    fn new() -> Option<Self> {
        // This variable names another folder for the tables.
        if std::env::var_os("PATH_LOCALE").is_some() {
            return None;
        }
        let table = std::fs::read("/usr/share/locale/en_US.UTF-8/LC_COLLATE").ok()?;
        (checksum(&table) == KNOWN).then(Self::known)
    }

    fn known() -> Self {
        let mut ranks = [0; 256];
        for (place, &b) in PLAIN.iter().enumerate() {
            ranks[usize::from(b)] = place as u8 + 1;
            ranks[usize::from(b.to_ascii_uppercase())] = place as u8 + 1;
        }
        Self(ranks)
    }

    /// The first characters decide most comparisons without a visit to the text.
    pub(crate) fn prefix(&self, text: &[u8]) -> u64 {
        let mut bytes = [0; 8];
        for (rank, &b) in bytes.iter_mut().zip(text) {
            *rank = self.0[usize::from(b)];
        }
        u64::from_be_bytes(bytes)
    }

    /// Compare two texts without a newline for which `plain` is true.
    pub(crate) fn compare(&self, a: &[u8], b: &[u8]) -> Ordering {
        let rank = |b: &u8| self.0[usize::from(*b)];
        let places = a.iter().map(rank).cmp(b.iter().map(rank));
        // Capitals have the lower bytes.
        places.then_with(|| b.cmp(a))
    }
}

fn checksum(table: &[u8]) -> u64 {
    table.chunks(8).fold(0, |sum, part| {
        let mut word = [0; 8];
        word[..part.len()].copy_from_slice(part);
        (sum ^ u64::from_le_bytes(word))
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            .rotate_left(29)
    })
}

/// Whether the text is printable ASCII and newlines only.
pub(crate) fn plain(text: &[u8]) -> bool {
    text.chunks(64).all(|part| {
        part.iter().fold(true, |plain, &b| {
            plain & (b.wrapping_sub(b' ') < 95 || b == b'\n')
        })
    })
}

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
            "C.UTF-8" => Some(Self { english: None }),
            "en_US.UTF-8" => Self::english(),
            _ => None,
        }
    }

    pub(crate) fn english() -> Option<Self> {
        let english = English {
            ranks: Ranks::new(),
            locale: OnceLock::new(),
        };
        // Loading the locale takes longer than sorting a short text.
        if english.ranks.is_none() {
            english.locale()?;
        }
        Some(Self {
            english: Some(english),
        })
    }

    pub(crate) fn byte_order(&self) -> bool {
        self.english.is_none()
    }

    /// The order of plain text, if it is known without asking macOS.
    pub(crate) fn ranks(&self) -> Option<&Ranks> {
        self.english.as_ref()?.ranks.as_ref()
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
        let Some(english) = &self.english else {
            return Some([wide, space]);
        };
        for part in text.chunks(64) {
            // Most text is printable ASCII, which needs no closer look.
            if plain(part) {
                continue;
            }
            // Comparisons need it from here on.
            english.locale()?;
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
        let Some(english) = &self.english else {
            return a.cmp(b);
        };
        let texts = (&a[..a.len() - 1], &b[..b.len() - 1]);
        if let Some(ranks) = &english.ranks
            && plain(texts.0)
            && plain(texts.1)
        {
            return ranks.compare(texts.0, texts.1);
        }
        let locale = english.locale().expect("the text was checked before");
        // SAFETY: both texts are terminated and the locale is alive.
        unsafe { strcoll_l(a.as_ptr().cast(), b.as_ptr().cast(), locale.0) }.cmp(&0)
    }

    // Different texts can be equal in a collation. The tools do not agree on
    // their order then, so None leaves them to the host.
    pub(crate) fn order(&self, a: &[u8], b: &[u8]) -> Option<Ordering> {
        if a == b {
            return Some(Ordering::Equal);
        }
        if let Some(ranks) = self.ranks()
            && plain(a)
            && plain(b)
        {
            return Some(ranks.compare(a, b));
        }
        if let Some(english) = &self.english {
            english.locale()?;
        }
        let order = self.compare(&[a, b"\0"].concat(), &[b, b"\0"].concat());
        (order != Ordering::Equal).then_some(order)
    }

    /// Sort distinct texts whose order is certain and return their positions.
    /// None means that two of them compare as equal.
    pub(crate) fn sorted(&self, texts: &[&[u8]]) -> Option<Vec<usize>> {
        if let Some(ranks) = self.ranks()
            && texts.iter().all(|text| plain(text))
        {
            let prefix = |(i, text): (usize, &&[u8])| (ranks.prefix(text), i);
            let mut order: Vec<_> = texts.iter().enumerate().map(prefix).collect();
            order.sort_unstable_by(|a, b| {
                let rest = || ranks.compare(texts[a.1], texts[b.1]);
                a.0.cmp(&b.0).then_with(rest)
            });
            return Some(order.into_iter().map(|(_, i)| i).collect());
        }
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

impl English {
    fn locale(&self) -> Option<&Locale> {
        let load = || {
            // SAFETY: the name is terminated and no base locale is given.
            let locale = unsafe {
                libc::newlocale(
                    // All that a comparison needs. The other parts take as long to load.
                    libc::LC_COLLATE_MASK | libc::LC_CTYPE_MASK,
                    c"en_US.UTF-8".as_ptr(),
                    std::ptr::null_mut(),
                )
            };
            (!locale.is_null()).then_some(Locale(locale))
        };
        self.locale.get_or_init(load).as_ref()
    }
}

impl Drop for Locale {
    fn drop(&mut self) {
        // SAFETY: new created this locale and nothing else refers to it.
        unsafe { libc::freelocale(self.0) };
    }
}

#[cfg(test)]
fn english(ranks: Option<Ranks>) -> Collator {
    let locale = OnceLock::new();
    Collator {
        english: Some(English { ranks, locale }),
    }
}

/// Every pair of texts with one or two characters, and random ones that differ late or only by case.
#[cfg(target_os = "macos")]
#[test]
fn plain_text_is_ordered_like_macos_without_its_locale() {
    let Some(ranks) = Ranks::new() else {
        eprintln!("macOS has a new text order. Compare it with PLAIN, then change KNOWN.");
        return;
    };
    let (own, mac) = (english(Some(ranks)), english(None));
    let chars: Vec<u8> = (b' '..=b'~').collect();
    let mut texts = vec![vec![0]];
    for &a in &chars {
        texts.push(vec![a, 0]);
        texts.extend(chars.iter().map(|&b| vec![a, b, 0]));
    }
    // A step without a common divisor meets every kind of pair.
    for a in texts.iter().step_by(37) {
        for b in &texts {
            assert_eq!(own.compare(a, b), mac.compare(a, b), "{a:?} {b:?}");
        }
    }
    let mut state = 26_u64;
    let mut pick = |n: usize| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as usize % n
    };
    let mut rows = Vec::new();
    for _ in 0..200_000 {
        let mut a: Vec<u8> = (0..pick(20)).map(|_| chars[pick(95)]).collect();
        let mut b = a[..a.len() - pick(a.len() + 1) / 4].to_vec();
        for b in &mut b {
            match pick(12) {
                0 => *b = chars[pick(95)],
                1..4 if b.is_ascii_alphabetic() => *b ^= 0x20,
                _ => {}
            }
        }
        rows.push(a.clone());
        a.push(0);
        b.push(0);
        assert_eq!(own.compare(&a, &b), mac.compare(&a, &b), "{a:?} {b:?}");
    }
    assert!(own.english.as_ref().unwrap().locale.get().is_none());
    rows.sort();
    rows.dedup();
    let rows: Vec<&[u8]> = rows.iter().map(Vec::as_slice).collect();
    assert_eq!(own.sorted(&rows), mac.sorted(&rows));
    // One other character, also a tab, goes to macOS.
    for text in ["a\t", "\u{e9}", "a\r", "\u{b}"] {
        assert!(!plain(text.as_bytes()));
        assert!(own.order(text.as_bytes(), b"a").is_some());
    }
    assert!(own.english.unwrap().locale.get().is_some());
}

#[cfg(target_os = "macos")]
#[test]
fn only_text_with_macos_weights_has_a_certain_order() {
    let collator = english(None);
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

#[test]
fn byte_order_sort_checks_utf8_before_emitting_borrowed_rows() {
    use std::io::Write;
    let c = Collator { english: None };
    let run = |data: &[u8]| {
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(data).unwrap();
        let mut out = Vec::new();
        let status =
            crate::sorted::sort(&f, &f.metadata().unwrap(), true, false, Some(&c), &mut out);
        (status.map(Result::unwrap), out)
    };
    let prefix = "0123456789abcdef";
    let input = format!("{prefix}é\n{prefix}z\n{prefix}é");
    let expected = format!("{prefix}z\n{prefix}é\n");
    assert_eq!(run(input.as_bytes()), (Some(0), expected.into_bytes()));
    assert_eq!(run(b"z\na\n\xff\n"), (None, Vec::new()));
}
