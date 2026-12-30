//! `SubtitleCharsetDetector`: decodes subtitle bytes that declare no charset (BOMs, valid UTF-8,
//! the language hint, then byte statistics) and repairs Hebrew double-encoded as Latin-1.
//!
//! Decoding goes through `encoding_rs` (the WHATWG encodings) instead of the JVM charsets; the
//! windows-1252 bytes the JVM leaves undefined (0x81, 0x8D, 0x8F, 0x90, 0x9D) are kept out of
//! the re-encoding table as upstream builds it.

use encoding_rs::{
    BIG5, EUC_KR, Encoding, GB18030, KOI8_R, SHIFT_JIS, UTF_16BE, UTF_16LE, WINDOWS_874, WINDOWS_1250,
    WINDOWS_1251, WINDOWS_1252, WINDOWS_1253, WINDOWS_1254, WINDOWS_1255, WINDOWS_1256, WINDOWS_1258,
};

const MAX_SAMPLE_BYTES: usize = 4096;

/// A charset the detector picks: UTF-8 or a legacy encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Charset {
    Utf8,
    Legacy(&'static Encoding),
}

/// Lenient decode: malformed input becomes U+FFFD.
fn decode_with(bytes: &[u8], charset: Charset) -> String {
    match charset {
        Charset::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
        Charset::Legacy(encoding) => encoding.decode_without_bom_handling(bytes).0.into_owned(),
    }
}

/// Strict decode: `None` on malformed input.
fn decode_strict(bytes: &[u8], encoding: &'static Encoding) -> Option<String> {
    encoding
        .decode_without_bom_handling_and_without_replacement(bytes)
        .map(|text| text.into_owned())
}

/// `decode`.
pub fn decode(bytes: &[u8], language_hint: Option<&str>) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let utf8 = String::from_utf8_lossy(&bytes[3..]).into_owned();
        return repair_double_encoded_utf8_if_needed(&utf8, language_hint);
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return decode_with(&bytes[2..], Charset::Legacy(UTF_16LE));
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return decode_with(&bytes[2..], Charset::Legacy(UTF_16BE));
    }
    if is_fast_valid_utf8(bytes) {
        let utf8 = String::from_utf8_lossy(bytes).into_owned();
        return repair_double_encoded_utf8_if_needed(&utf8, language_hint);
    }
    let charset = resolve_charset_from_language_hint(bytes, language_hint)
        .unwrap_or_else(|| detect_universal_charset(bytes));
    let decoded = decode_with(bytes, charset);
    repair_double_encoded_utf8_if_needed(&decoded, language_hint)
}

fn hint_language(language_hint: Option<&str>) -> Option<(String, String)> {
    let normalized = language_hint?.trim().to_lowercase();
    if normalized.is_empty() {
        return None;
    }
    let lang = normalized
        .split('-')
        .next()
        .unwrap_or_default()
        .split('_')
        .next()
        .unwrap_or_default()
        .to_owned();
    Some((normalized, lang))
}

/// The windows-1252 re-encoding table (`win1252Encoding`).
fn win1252_byte(char: char) -> Option<u8> {
    const UNDEFINED: [u8; 5] = [0x81, 0x8D, 0x8F, 0x90, 0x9D];
    static TABLE: std::sync::OnceLock<std::collections::HashMap<char, u8>> = std::sync::OnceLock::new();
    TABLE
        .get_or_init(|| {
            (0u8..=255)
                .filter(|byte| !UNDEFINED.contains(byte))
                .filter_map(|byte| {
                    let decoded = decode_strict(&[byte], WINDOWS_1252)?;
                    let mut chars = decoded.chars();
                    let char = chars.next()?;
                    (chars.next().is_none() && char != '\u{FFFD}').then_some((char, byte))
                })
                .collect()
        })
        .get(&char)
        .copied()
}

/// `repairDoubleEncodedUtf8IfNeeded`: Hebrew saved as windows-1255 bytes read as Latin-1.
pub fn repair_double_encoded_utf8_if_needed(text: &str, language_hint: Option<&str>) -> String {
    if text.is_empty() {
        return text.to_owned();
    }
    let lang = hint_language(language_hint).map(|(_, lang)| lang);
    let is_hebrew_hint = lang
        .as_deref()
        .is_some_and(|lang| lang == "heb" || lang == "he" || lang == "iw" || lang.starts_with("hebrew"));
    if !is_hebrew_hint && lang.as_deref().is_some_and(|lang| !lang.trim().is_empty()) {
        return text.to_owned();
    }
    let words: Vec<&str> = text
        .split_whitespace()
        .filter(|word| word.chars().count() >= 2 && word.chars().any(char::is_alphabetic))
        .collect();
    if words.is_empty() {
        return text.to_owned();
    }
    const ALLOWED: &str = "<i></i>-.,!?:'\"<>/\\_()";
    let mojibake = words
        .iter()
        .filter(|word| {
            word.chars()
                .all(|char| ('\u{00E0}'..='\u{00FA}').contains(&char) || ALLOWED.contains(char))
        })
        .count();
    let threshold = if is_hebrew_hint { 5 } else { 10 };
    if mojibake >= threshold && mojibake * 2 >= words.len() {
        let bytes: Option<Vec<u8>> = text.chars().map(win1252_byte).collect();
        if let Some(bytes) = bytes {
            let candidate = decode_with(&bytes, Charset::Legacy(WINDOWS_1255));
            let hebrew = candidate
                .chars()
                .filter(|char| ('\u{0590}'..='\u{05FF}').contains(char))
                .count();
            if hebrew >= 10 {
                return candidate;
            }
        }
    }
    text.to_owned()
}

fn resolve_charset_from_language_hint(bytes: &[u8], language_hint: Option<&str>) -> Option<Charset> {
    let (normalized, lang) = hint_language(language_hint)?;
    let l = lang.as_str();
    let starts = |prefix: &str| l.starts_with(prefix);
    let any = |codes: &[&str]| codes.contains(&l);
    let encoding = if any(&["heb", "he", "iw"]) || starts("hebrew") {
        WINDOWS_1255
    } else if any(&["ara", "ar"]) || starts("arabic") {
        WINDOWS_1256
    } else if any(&["ell", "el", "gre"]) || starts("greek") {
        WINDOWS_1253
    } else if any(&["tur", "tr"]) || starts("turkish") {
        WINDOWS_1254
    } else if any(&[
        "rus", "ru", "ukr", "uk", "bel", "be", "bul", "bg", "mkd", "mk", "srp", "sr",
    ]) || ["russian", "ukrainian", "bulgarian", "serbian", "cyrillic"]
        .iter()
        .any(|p| starts(p))
    {
        if has_koi8_vowels(bytes) {
            KOI8_R
        } else {
            WINDOWS_1251
        }
    } else if any(&[
        "por", "pt", "spa", "es", "fra", "fre", "fr", "deu", "ger", "de", "ita", "it", "nld", "dut", "nl",
        "eng", "en", "dan", "da", "swe", "sv", "nor", "no", "fin", "fi", "cat", "ca", "glg", "gl", "eus",
        "baq", "eu",
    ]) || [
        "portuguese",
        "spanish",
        "french",
        "german",
        "italian",
        "dutch",
        "english",
        "danish",
        "swedish",
        "norwegian",
        "finnish",
        "catalan",
        "galician",
        "basque",
    ]
    .iter()
    .any(|p| starts(p))
    {
        WINDOWS_1252
    } else if any(&["tha", "th"]) || starts("thai") {
        WINDOWS_874
    } else if any(&["vie", "vi"]) || starts("vietnamese") {
        WINDOWS_1258
    } else if any(&[
        "pol", "pl", "ces", "cs", "cze", "hun", "hu", "slv", "sl", "hrv", "hr", "ron", "ro", "rum", "slk",
        "sk",
    ]) || [
        "polish",
        "czech",
        "hungarian",
        "romanian",
        "croatian",
        "slovak",
        "slovenian",
    ]
    .iter()
    .any(|p| starts(p))
    {
        WINDOWS_1250
    } else if any(&["zho", "zh", "chi"]) || starts("chinese") {
        if ["tw", "hk", "traditional", "hant"]
            .iter()
            .any(|t| normalized.contains(t))
        {
            BIG5
        } else if ["cn", "sg", "simplified", "hans"]
            .iter()
            .any(|t| normalized.contains(t))
        {
            GB18030
        } else if decode_strict(bytes, BIG5).is_some() {
            BIG5
        } else {
            GB18030
        }
    } else if any(&["jpn", "ja"]) || starts("japanese") {
        SHIFT_JIS
    } else if any(&["kor", "ko"]) || starts("korean") {
        EUC_KR
    } else {
        return None;
    };
    Some(Charset::Legacy(encoding))
}

fn has_koi8_vowels(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(MAX_SAMPLE_BYTES)];
    let russian = sample
        .iter()
        .filter(|b| matches!(b, 0xEE | 0xE0 | 0xE5 | 0xE8 | 0xFF | 0xFB))
        .count();
    let koi8 = sample
        .iter()
        .filter(|b| matches!(b, 0xCF | 0xC1 | 0xC5 | 0xC9 | 0xD5 | 0xDF))
        .count();
    koi8 > russian && koi8 >= 3
}

/// `isFastValidUtf8` (overlong and surrogate forms are not rejected, as upstream).
fn is_fast_valid_utf8(bytes: &[u8]) -> bool {
    let continuation = |byte: u8| byte & 0xC0 == 0x80;
    let mut i = 0;
    let end = bytes.len();
    while i < end {
        let b1 = bytes[i];
        i += 1;
        if b1 <= 0x7F {
            continue;
        }
        let needed = match b1 {
            0xC2..=0xDF => 1,
            0xE0..=0xEF => 2,
            0xF0..=0xF4 => 3,
            _ => return false,
        };
        // Upstream checks that the continuation bytes are there before reading them.
        if i + needed > end {
            return false;
        }
        for _ in 0..needed {
            if !continuation(bytes[i]) {
                return false;
            }
            i += 1;
        }
    }
    true
}

fn count_block_matches(
    bytes: &[u8],
    encoding: &'static Encoding,
    block: std::ops::RangeInclusive<char>,
) -> usize {
    decode_strict(bytes, encoding).map_or(0, |decoded| {
        decoded.chars().filter(|char| block.contains(char)).count()
    })
}

fn latin_scores(sample: &[u8]) -> (usize, usize, usize) {
    let mut turkish = 0;
    let mut central = 0;
    let mut vietnamese = 0;
    for &b in sample {
        if matches!(b, 0xCC | 0xD2 | 0xF2 | 0xF5) {
            vietnamese += 1;
        }
        if matches!(b, 0xF0 | 0xFE | 0xFD | 0xD0 | 0xDE | 0xDD) {
            turkish += 1;
        }
        if matches!(
            b,
            0xB9 | 0xB3
                | 0x9C
                | 0x9F
                | 0x9A
                | 0x9E
                | 0x8C
                | 0x8F
                | 0x8A
                | 0x8E
                | 0x8D
                | 0x9D
                | 0xCF
                | 0xEF
                | 0xBE
        ) {
            central += 1;
        }
    }
    (turkish, central, vietnamese)
}

/// `detectUniversalCharset`.
fn detect_universal_charset(bytes: &[u8]) -> Charset {
    let Some(start) = bytes.iter().position(|b| *b >= 0x80) else {
        return Charset::Utf8;
    };
    let sample_offset = if start > 0 { start - start.min(100) } else { 0 };
    let sample_length = (bytes.len() - sample_offset).min(MAX_SAMPLE_BYTES);
    let sample = &bytes[sample_offset..sample_offset + sample_length];

    let mut ascii_letters = 0;
    let mut non_ascii = 0;
    let mut consecutive = 0;
    let mut max_consecutive = 0;
    for &b in sample {
        if b.is_ascii_alphabetic() {
            ascii_letters += 1;
            consecutive = 0;
        } else if b >= 0x80 {
            non_ascii += 1;
            consecutive += 1;
            max_consecutive = max_consecutive.max(consecutive);
        } else {
            consecutive = 0;
        }
    }
    if non_ascii == 0 {
        return Charset::Utf8;
    }

    let mut hiragana = 0;
    let mut i = 0;
    while i + 1 < sample.len() {
        if sample[i] == 0x82 && (0x9F..=0xF1).contains(&sample[i + 1]) {
            hiragana += 1;
            i += 1;
        }
        i += 1;
    }
    if hiragana >= 2 {
        return Charset::Legacy(SHIFT_JIS);
    }

    let hangul = count_block_matches(sample, EUC_KR, '\u{AC00}'..='\u{D7AF}');
    let hanzi = count_block_matches(sample, GB18030, '\u{4E00}'..='\u{9FFF}');
    if hangul >= 4 && hangul >= hanzi && max_consecutive >= 4 {
        return Charset::Legacy(EUC_KR);
    }

    let thai_early = sample.iter().filter(|b| (0xA1..=0xBF).contains(*b)).count();
    if thai_early * 4 >= non_ascii && thai_early >= 4 {
        return Charset::Legacy(WINDOWS_874);
    }

    if hanzi >= 4 && max_consecutive >= 6 {
        let mut big5_trail = 0;
        let mut i = 0;
        while i + 1 < sample.len() {
            if (0xA1..=0xF9).contains(&sample[i]) && (0x40..=0x7E).contains(&sample[i + 1]) {
                big5_trail += 1;
                i += 1;
            }
            i += 1;
        }
        if big5_trail >= 2 && decode_strict(sample, BIG5).is_some() {
            return Charset::Legacy(BIG5);
        }
        return Charset::Legacy(GB18030);
    }

    if ascii_letters >= non_ascii || max_consecutive <= 2 {
        let (turkish, central, vietnamese) = latin_scores(sample);
        if turkish >= 2 && turkish > central {
            return Charset::Legacy(WINDOWS_1254);
        }
        if central >= 2 && central >= vietnamese {
            return Charset::Legacy(WINDOWS_1250);
        }
        if vietnamese >= 2 {
            return Charset::Legacy(WINDOWS_1258);
        }
        return Charset::Legacy(WINDOWS_1252);
    }

    let mut thai = 0;
    let mut hebrew = 0;
    let mut arabic_al = 0;
    let mut russian = 0;
    let mut koi8 = 0;
    let mut greek = 0;
    let mut c0_df = 0;
    for (index, &b) in sample.iter().enumerate() {
        if (0xA1..=0xBF).contains(&b) {
            thai += 1;
        }
        if (0xE0..=0xFA).contains(&b) {
            hebrew += 1;
        }
        if (0xC0..=0xDF).contains(&b) {
            c0_df += 1;
        }
        if matches!(b, 0xEE | 0xE0 | 0xE5 | 0xE8 | 0xFF | 0xFB | 0xF3 | 0xFD | 0xFE) {
            russian += 1;
        }
        if matches!(b, 0xCF | 0xC1 | 0xC5 | 0xC9 | 0xD5 | 0xDF) {
            koi8 += 1;
        }
        if matches!(
            b,
            0xE1 | 0xEF
                | 0xE5
                | 0xE7
                | 0xFD
                | 0xFE
                | 0xE9
                | 0xF5
                | 0xF9
                | 0xDC
                | 0xDD
                | 0xDE
                | 0xDF
                | 0xFA
                | 0xFB
                | 0xFC
        ) {
            greek += 1;
        }
        if b == 0xC7 && sample.get(index + 1) == Some(&0xE1) {
            arabic_al += 1;
        }
    }
    if hebrew == non_ascii && hebrew >= 4 && c0_df == 0 {
        return Charset::Legacy(WINDOWS_1255);
    }
    if thai * 4 >= non_ascii && thai >= 4 {
        return Charset::Legacy(WINDOWS_874);
    }
    if arabic_al > 0 {
        return Charset::Legacy(WINDOWS_1256);
    }
    if koi8 > russian && koi8 >= 3 {
        return Charset::Legacy(KOI8_R);
    }
    if russian > greek && russian >= 4 {
        return Charset::Legacy(WINDOWS_1251);
    }
    if greek > russian && greek >= 4 {
        return Charset::Legacy(WINDOWS_1253);
    }
    let (turkish, central, vietnamese) = latin_scores(sample);
    if turkish > central && turkish > 0 {
        return Charset::Legacy(WINDOWS_1254);
    }
    if central > 0 && central >= vietnamese {
        return Charset::Legacy(WINDOWS_1250);
    }
    if vietnamese >= 2 {
        return Charset::Legacy(WINDOWS_1258);
    }
    Charset::Legacy(WINDOWS_1252)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boms_and_utf8_pass_through() {
        assert_eq!(decode(b"\xEF\xBB\xBFol\xC3\xA1", None), "olá");
        assert_eq!(decode(&[0xFF, 0xFE, b'h', 0, b'i', 0], None), "hi");
        assert_eq!(decode("ação".as_bytes(), Some("pt")), "ação");
    }

    #[test]
    fn legacy_bytes_follow_the_language_hint_or_statistics() {
        // windows-1252 Portuguese.
        assert_eq!(decode(b"Ent\xE3o, est\xE1 bem", Some("por")), "Então, está bem");
        assert_eq!(decode(b"Ent\xE3o, est\xE1 bem", None), "Então, está bem");
        // windows-1255 Hebrew ("shalom").
        assert_eq!(
            decode(b"\xF9\xEC\xE5\xED \xF9\xEC\xE5\xED", Some("he")),
            "שלום שלום"
        );
        // windows-1251 Russian ("privet").
        assert_eq!(decode(b"\xEF\xF0\xE8\xE2\xE5\xF2", Some("ru")), "привет");
    }

    #[test]
    fn double_encoded_hebrew_is_repaired() {
        let word = "\u{00F9}\u{00EC}\u{00E5}\u{00ED}"; // windows-1255 bytes of "shalom" read as Latin-1
        let text = std::iter::repeat_n(word, 12).collect::<Vec<_>>().join(" ");
        let repaired = repair_double_encoded_utf8_if_needed(&text, Some("heb"));
        assert!(repaired.starts_with("שלום"));
        assert_eq!(repair_double_encoded_utf8_if_needed(&text, Some("fr")), text);
    }
}
