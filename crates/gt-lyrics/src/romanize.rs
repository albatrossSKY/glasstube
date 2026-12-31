/// Automatically romanizes lyric lines containing Japanese Kana (Hiragana/Katakana)
/// or Korean Hangul into readable Hepburn Romaji / Revised Romanization.
///
/// Returns `None` for lines that are already Latin-script so English/European songs stay clean.
pub fn romanize_line(text: &str) -> Option<String> {
    let has_cjk_phonetic = text
        .chars()
        .any(|c| is_hiragana(c) || is_katakana(c) || is_hangul(c));
    if !has_cjk_phonetic {
        return None;
    }

    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() * 2);
    let mut i = 0usize;
    let mut geminate = false;

    while i < chars.len() {
        let c = chars[i];

        if is_hangul(c) {
            out.push_str(&romanize_hangul_syllable(c));
            i += 1;
            continue;
        }

        // Japanese small tsu (`っ` / `ッ`) doubles the following consonant.
        if c == 'っ' || c == 'ッ' {
            geminate = true;
            i += 1;
            continue;
        }

        // Katakana long vowel mark (`ー`) repeats the last vowel.
        if c == 'ー' {
            if let Some(last_v) = out
                .chars()
                .rev()
                .find(|ch| matches!(ch, 'a' | 'e' | 'i' | 'o' | 'u'))
            {
                out.push(last_v);
            }
            i += 1;
            continue;
        }

        if is_hiragana(c) || is_katakana(c) {
            let h1 = to_hiragana(c);
            let mut matched = None;
            if i + 1 < chars.len() {
                let h2 = to_hiragana(chars[i + 1]);
                if let Some(digraph) = kana_digraph(h1, h2) {
                    matched = Some((digraph, 2));
                }
            }
            let (romaji, step) = matched.unwrap_or_else(|| (kana_single(h1), 1));
            if geminate {
                if let Some(first) = romaji.chars().next()
                    && first.is_ascii_alphabetic()
                {
                    out.push(if first == 'c' { 't' } else { first });
                }
                geminate = false;
            }
            out.push_str(romaji);
            i += step;
            continue;
        }

        geminate = false;
        out.push(c);
        i += 1;
    }

    let cleaned = out.trim().to_string();
    if cleaned.is_empty() || cleaned == text.trim() {
        None
    } else {
        Some(cleaned)
    }
}

fn is_hiragana(c: char) -> bool {
    ('\u{3040}'..='\u{309F}').contains(&c)
}

fn is_katakana(c: char) -> bool {
    ('\u{30A0}'..='\u{30FF}').contains(&c)
}

fn is_hangul(c: char) -> bool {
    ('\u{AC00}'..='\u{D7A3}').contains(&c)
}

fn to_hiragana(c: char) -> char {
    if ('\u{30A1}'..='\u{30F6}').contains(&c) {
        char::from_u32(c as u32 - 0x60).unwrap_or(c)
    } else {
        c
    }
}

/// Algorithmic Unicode decomposition for all 11,172 Korean Hangul syllables (Revised Romanization).
fn romanize_hangul_syllable(c: char) -> String {
    const INITIALS: [&str; 19] = [
        "g", "kk", "n", "d", "tt", "r", "m", "b", "pp", "s", "ss", "", "j", "jj", "ch", "k", "t",
        "p", "h",
    ];
    const MEDIALS: [&str; 21] = [
        "a", "ae", "ya", "yae", "eo", "e", "yeo", "ye", "o", "wa", "wae", "oe", "yo", "u", "wo",
        "we", "wi", "yu", "eu", "ui", "i",
    ];
    const FINALS: [&str; 28] = [
        "", "k", "k", "k", "n", "n", "n", "t", "l", "l", "l", "l", "l", "l", "l", "l", "m", "p",
        "p", "t", "t", "ng", "t", "t", "k", "t", "p", "t",
    ];

    let s_idx = c as u32 - 0xAC00;
    let initial = (s_idx / 588) as usize;
    let medial = ((s_idx % 588) / 28) as usize;
    let final_c = (s_idx % 28) as usize;

    format!(
        "{}{}{}",
        INITIALS[initial], MEDIALS[medial], FINALS[final_c]
    )
}

fn kana_digraph(a: char, b: char) -> Option<&'static str> {
    match (a, b) {
        ('き', 'ゃ') => Some("kya"),
        ('き', 'ゅ') => Some("kyu"),
        ('き', 'ょ') => Some("kyo"),
        ('ぎ', 'ゃ') => Some("gya"),
        ('ぎ', 'ゅ') => Some("gyu"),
        ('ぎ', 'ょ') => Some("gyo"),
        ('し', 'ゃ') => Some("sha"),
        ('し', 'ゅ') => Some("shu"),
        ('し', 'ょ') => Some("sho"),
        ('じ', 'ゃ') => Some("ja"),
        ('じ', 'ゅ') => Some("ju"),
        ('じ', 'ょ') => Some("jo"),
        ('ち', 'ゃ') => Some("cha"),
        ('ち', 'ゅ') => Some("chu"),
        ('ち', 'ょ') => Some("cho"),
        ('に', 'ゃ') => Some("nya"),
        ('に', 'ゅ') => Some("nyu"),
        ('に', 'ょ') => Some("nyo"),
        ('ひ', 'ゃ') => Some("hya"),
        ('ひ', 'ゅ') => Some("hyu"),
        ('ひ', 'ょ') => Some("hyo"),
        ('び', 'ゃ') => Some("bya"),
        ('び', 'ゅ') => Some("byu"),
        ('び', 'ょ') => Some("byo"),
        ('ぴ', 'ゃ') => Some("pya"),
        ('ぴ', 'ゅ') => Some("pyu"),
        ('ぴ', 'ょ') => Some("pyo"),
        ('み', 'ゃ') => Some("mya"),
        ('み', 'ゅ') => Some("myu"),
        ('み', 'ょ') => Some("myo"),
        ('り', 'ゃ') => Some("rya"),
        ('り', 'ゅ') => Some("ryu"),
        ('り', 'ょ') => Some("ryo"),
        _ => None,
    }
}

fn kana_single(c: char) -> &'static str {
    match c {
        'あ' | 'ぁ' => "a",
        'い' | 'ぃ' => "i",
        'う' | 'ぅ' => "u",
        'え' | 'ぇ' => "e",
        'お' | 'ぉ' => "o",
        'か' => "ka",
        'き' => "ki",
        'く' => "ku",
        'け' => "ke",
        'こ' => "ko",
        'が' => "ga",
        'ぎ' => "gi",
        'ぐ' => "gu",
        'げ' => "ge",
        'ご' => "go",
        'さ' => "sa",
        'し' => "shi",
        'す' => "su",
        'せ' => "se",
        'そ' => "so",
        'ざ' => "za",
        'じ' => "ji",
        'ず' => "zu",
        'ぜ' => "ze",
        'ぞ' => "zo",
        'た' => "ta",
        'ち' => "chi",
        'つ' => "tsu",
        'て' => "te",
        'と' => "to",
        'だ' => "da",
        'ぢ' => "ji",
        'づ' => "zu",
        'で' => "de",
        'ど' => "do",
        'な' => "na",
        'に' => "ni",
        'ぬ' => "nu",
        'ね' => "ne",
        'の' => "no",
        'は' => "ha",
        'ひ' => "hi",
        'ふ' => "fu",
        'へ' => "he",
        'ほ' => "ho",
        'ば' => "ba",
        'び' => "bi",
        'ぶ' => "bu",
        'べ' => "be",
        'ぼ' => "bo",
        'ぱ' => "pa",
        'ぴ' => "pi",
        'ぷ' => "pu",
        'ぺ' => "pe",
        'ぽ' => "po",
        'ま' => "ma",
        'み' => "mi",
        'む' => "mu",
        'め' => "me",
        'も' => "mo",
        'や' | 'ゃ' => "ya",
        'ゆ' | 'ゅ' => "yu",
        'よ' | 'ょ' => "yo",
        'ら' => "ra",
        'り' => "ri",
        'る' => "ru",
        'れ' => "re",
        'ろ' => "ro",
        'わ' => "wa",
        'を' => "o",
        'ん' => "n",
        'ヴ' => "vu",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn romanizes_japanese_and_korean_and_skips_english() {
        assert_eq!(romanize_line("Hello world"), None);
        assert_eq!(romanize_line("こんにちは").as_deref(), Some("konnichiha"));
        assert_eq!(romanize_line("アニメ").as_deref(), Some("anime"));
        assert_eq!(romanize_line("しゃしん").as_deref(), Some("shashin"));
        assert_eq!(romanize_line("사랑해").as_deref(), Some("saranghae"));
    }
}
