//! The user's own order for characters, from the system's collation tables.
//!
//! Explorer sorts names with the shell's `StrCmpLogicalW`, whose text half is the locale's
//! collation: pinyin on a zh-CN Windows (白菜 above 苹果), letters with their accents beside the
//! plain ones, and so on. `rf_core::sort` compares names itself — digit runs as numbers, weights
//! for the ASCII signs — and a code point says nothing about that order, so the app installs
//! [`compare_chars`] there at startup (issue 1071).

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;

use windows::core::PCWSTR;
use windows::Win32::Foundation::LPARAM;
use windows::Win32::Globalization::{LCMapStringEx, LCMAP_SORTKEY};

thread_local! {
    /// Each character's sort key, made once: a sort asks after the same few hundred characters
    /// again and again (a folder of Chinese names), and one key is a trip through NLS.
    static KEYS: RefCell<HashMap<char, Rc<[u8]>>> = RefCell::new(HashMap::new());
}

/// Orders two characters the way the user's Windows does, which is how Explorer orders them.
pub fn compare_chars(a: char, b: char) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }
    let (ka, kb) = (key(a), key(b));
    ka.cmp(&kb)
}

fn key(c: char) -> Rc<[u8]> {
    if let Some(key) = KEYS.with(|keys| keys.borrow().get(&c).cloned()) {
        return key;
    }
    let key: Rc<[u8]> = sort_key(PCWSTR::null(), c).into();
    KEYS.with(|keys| keys.borrow_mut().insert(c, Rc::clone(&key)));
    key
}

/// The character's NLS sort key: the bytes whose memcmp order is the collation's order. The
/// locale is a parameter so a test can ask for one (zh-CN's pinyin) whatever Windows this runs on.
fn sort_key(locale: PCWSTR, c: char) -> Vec<u8> {
    let mut unit = [0u16; 2];
    let src = c.encode_utf16(&mut unit);
    // (a sort key is counted in bytes, the binding counts the slice it is handed: a u16 buffer as
    // long as the key is big holds twice the bytes, and the count it passes is the one NLS wants)
    let need = unsafe { LCMapStringEx(locale, LCMAP_SORTKEY, src, None, None, None, LPARAM(0)) };
    if need <= 0 {
        return (c as u32).to_be_bytes().to_vec();
    }
    let mut buf = vec![0u16; need as usize];
    let written = unsafe { LCMapStringEx(locale, LCMAP_SORTKEY, src, Some(&mut buf), None, None, LPARAM(0)) };
    if written <= 0 || written > need {
        // (no key: the code point, so the order stays total and this shows up as itself)
        return (c as u32).to_be_bytes().to_vec();
    }
    // SAFETY: the buffer holds `need` u16s, so `written` (at most `need`) bytes of it are there.
    unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), written as usize) }.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::w;

    /// zh-CN's order, asked for by name: Windows carries every locale's tables, so the test says
    /// what it is about (pinyin) on whatever locale the machine running it has.
    fn zh(a: char, b: char) -> Ordering {
        sort_key(w!("zh-CN"), a).cmp(&sort_key(w!("zh-CN"), b))
    }

    #[test]
    fn the_scripts_a_code_point_cannot_order() {
        // pinyin, as Explorer has it on a zh-CN Windows (issue 1071): bai, da, dian, huo, ping
        assert_eq!(zh('白', '大'), Ordering::Less);
        assert_eq!(zh('大', '电'), Ordering::Less);
        assert_eq!(zh('火', '苹'), Ordering::Less);
        // the code point order is another one (苹 U+82F9 is above 白 U+767D)
        assert_eq!(zh('苹', '白'), Ordering::Greater);
        // Han after the Latin letters and the digits, as Explorer has them
        assert_eq!(zh('苹', 'Z'), Ordering::Greater);
        assert_eq!(zh('苹', '9'), Ordering::Greater);
        // a sign before a digit
        assert_eq!(zh('：', '3'), Ordering::Less);
        // accented letters beside their base letter, not after z
        assert_eq!(zh('é', 'f'), Ordering::Less);
    }

    #[test]
    fn whole_names_in_explorer_order() {
        let mut names =
            vec!["苹果.txt", "Zebra.txt", "电脑10.txt", "大米10.txt", "白菜.txt", "火车.txt", "大米9.txt", "电脑2.txt"];
        names.sort_by(|a, b| rf_core::sort::natural_cmp_with(zh, a, b));
        assert_eq!(
            names,
            vec![
                "Zebra.txt",
                "白菜.txt",
                "大米9.txt",
                "大米10.txt",
                "电脑2.txt",
                "电脑10.txt",
                "火车.txt",
                "苹果.txt",
            ]
        );
    }
}
