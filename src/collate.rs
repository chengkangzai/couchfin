//! Sorting titles the way people expect across scripts, and the letters of the A–Z rail.
//!
//! The order follows what phone contact lists and media apps do:
//!
//! - `#`: titles that start with a digit or a symbol come first
//! - A–Z: Latin titles, with accents ignored ("Élite" sorts as "elite"). Chinese titles join
//!   them by their pinyin, so 北京 sits under B next to "Batman"
//! - ㄱ–ㅎ: Korean titles, in dictionary (가나다) order, indexed by first consonant
//! - あ–わ: Japanese kana titles, indexed by kana row; katakana sorts with hiragana
//!
//! Chinese and Japanese kanji share characters, so kanji titles are read as Chinese (pinyin).

use deunicode::deunicode;

/// Where a title sorts: (section, index letter, key). Sort by (section, key).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct SortKey {
    pub section: u8,
    pub key: String,
    pub letter: String,
}

const HANGUL_INITIALS: [char; 19] =
    ['ㄱ', 'ㄲ', 'ㄴ', 'ㄷ', 'ㄸ', 'ㄹ', 'ㅁ', 'ㅂ', 'ㅃ', 'ㅅ', 'ㅆ', 'ㅇ', 'ㅈ', 'ㅉ', 'ㅊ', 'ㅋ', 'ㅌ', 'ㅍ', 'ㅎ'];

/// Kana rows: (first hiragana of the row, row label).
const KANA_ROWS: [(char, char); 10] = [
    ('ぁ', 'あ'),
    ('か', 'か'),
    ('さ', 'さ'),
    ('た', 'た'),
    ('な', 'な'),
    ('は', 'は'),
    ('ま', 'ま'),
    ('ゃ', 'や'),
    ('ら', 'ら'),
    ('ゎ', 'わ'),
];

fn is_hangul(c: char) -> bool {
    ('\u{AC00}'..='\u{D7A3}').contains(&c)
}

/// katakana → hiragana, so both kana sort together
fn hira(c: char) -> char {
    if ('\u{30A1}'..='\u{30F6}').contains(&c) { char::from_u32(c as u32 - 0x60).unwrap_or(c) } else { c }
}

fn is_kana(c: char) -> bool {
    ('\u{3041}'..='\u{3096}').contains(&hira(c))
}

/// Romanised, lower-case text used for A–Z ordering and for searching ("北京" → "bei jing").
pub fn latin(s: &str) -> String {
    deunicode(s).to_lowercase()
}

/// The first letter of each word of the romanised text ("北京" → "bj"): lets "bj" find 北京.
pub fn initials(s: &str) -> String {
    latin(s).split(|c: char| !c.is_alphanumeric()).filter_map(|w| w.chars().next()).collect()
}

pub fn sort_key(title: &str) -> SortKey {
    let t = title.trim_start_matches(|c: char| c.is_whitespace() || "\"'“‘「『([【《<".contains(c));
    let first = t.chars().next().unwrap_or(' ');
    if is_hangul(first) {
        let initial = HANGUL_INITIALS[((first as u32 - 0xAC00) / 588) as usize];
        // ㄲ ㄸ ㅃ ㅆ ㅉ are filed under ㄱ ㄷ ㅂ ㅅ ㅈ, as in dictionaries
        let letter = match initial {
            'ㄲ' => 'ㄱ',
            'ㄸ' => 'ㄷ',
            'ㅃ' => 'ㅂ',
            'ㅆ' => 'ㅅ',
            'ㅉ' => 'ㅈ',
            c => c,
        };
        // Hangul syllables are encoded in dictionary order, so the text itself is the key
        return SortKey { section: 2, key: t.to_lowercase(), letter: letter.to_string() };
    }
    if is_kana(first) {
        let h = hira(first);
        let row = KANA_ROWS.iter().rev().find(|(start, _)| h >= *start).map(|r| r.1).unwrap_or('あ');
        return SortKey { section: 3, key: t.chars().map(hira).collect(), letter: row.to_string() };
    }
    let key = latin(t);
    let key = key.trim_start();
    match key.chars().next() {
        Some(c) if c.is_ascii_alphabetic() => {
            SortKey { section: 1, key: key.to_string(), letter: c.to_ascii_uppercase().to_string() }
        }
        _ => SortKey { section: 0, key: key.to_string(), letter: "#".into() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(titles: &[&str]) -> Vec<String> {
        let mut v: Vec<(SortKey, String)> = titles.iter().map(|t| (sort_key(t), t.to_string())).collect();
        v.sort();
        v.into_iter().map(|x| x.1).collect()
    }

    #[test]
    fn mixed_scripts_sort_like_contacts() {
        assert_eq!(
            order(&[
                "사랑의 불시착",
                "Zootopia",
                "北京遇上西雅图",
                "Avatar",
                "3 Idiots",
                "あの花",
                "鬼滅の刃",
                "Élite",
                "가족"
            ]),
            vec![
                "3 Idiots",
                "Avatar",
                "北京遇上西雅图",
                "Élite",
                "鬼滅の刃",
                "Zootopia",
                "가족",
                "사랑의 불시착",
                "あの花"
            ]
        );
    }

    #[test]
    fn letters() {
        assert_eq!(sort_key("北京").letter, "B");
        assert_eq!(sort_key("까치").letter, "ㄱ");
        assert_eq!(sort_key("하나").letter, "ㅎ");
        assert_eq!(sort_key("カウボーイ").letter, "か");
        assert_eq!(sort_key("「進撃の巨人」").letter, "J"); // 进 jin
        assert_eq!(sort_key("100 Foot Wave").letter, "#");
    }

    #[test]
    fn search_helpers() {
        assert_eq!(initials("北京遇上西雅图"), "bjysxyt");
        assert!(latin("사랑").contains("sarang"));
    }
}
