#[cfg(test)]
mod tests;

const FULL_SCAN_CHARS: usize = 200_000;
const SAMPLE_COUNT: usize = 4;
const SAMPLE_CHARS: usize = 50_000;
const MIN_COUNTED_CHARS: usize = 80;
const MOJIBAKE: [char; 4] = ['縺', '繝', '繧', 'ｮ'];

const SCRIPTS: [(u32, u32, &str); 50] = [
    (0x0041, 0x024F, "latin"),
    (0x0250, 0x02AF, "latin"),
    (0x0370, 0x03FF, "greek"),
    (0x0400, 0x052F, "cyrillic"),
    (0x0530, 0x058F, "armenian"),
    (0x0590, 0x05FF, "hebrew"),
    (0x0600, 0x06FF, "arabic"),
    (0x0750, 0x077F, "arabic"),
    (0x08A0, 0x08FF, "arabic"),
    (0x0900, 0x097F, "devanagari"),
    (0x0980, 0x09FF, "bengali"),
    (0x0A00, 0x0A7F, "gurmukhi"),
    (0x0A80, 0x0AFF, "gujarati"),
    (0x0B00, 0x0B7F, "oriya"),
    (0x0B80, 0x0BFF, "tamil"),
    (0x0C00, 0x0C7F, "telugu"),
    (0x0C80, 0x0CFF, "kannada"),
    (0x0D00, 0x0D7F, "malayalam"),
    (0x0D80, 0x0DFF, "sinhala"),
    (0x0E00, 0x0E7F, "thai"),
    (0x0E80, 0x0EFF, "lao"),
    (0x0F00, 0x0FFF, "tibetan"),
    (0x1000, 0x109F, "myanmar"),
    (0x10A0, 0x10FF, "georgian"),
    (0x1100, 0x11FF, "hangul"),
    (0x1780, 0x17FF, "khmer"),
    (0x1C80, 0x1C8F, "cyrillic"),
    (0x1E00, 0x1EFF, "latin"),
    (0x1F00, 0x1FFF, "greek"),
    (0x2C60, 0x2C7F, "latin"),
    (0x2DE0, 0x2DFF, "cyrillic"),
    (0x3040, 0x30FF, "cjk"),
    (0x3100, 0x312F, "cjk"),
    (0x3130, 0x318F, "hangul"),
    (0x31F0, 0x31FF, "cjk"),
    (0x3400, 0x4DBF, "cjk"),
    (0x4E00, 0x9FFF, "cjk"),
    (0xA640, 0xA69F, "cyrillic"),
    (0xA720, 0xA7FF, "latin"),
    (0xA960, 0xA97F, "hangul"),
    (0xAC00, 0xD7FF, "hangul"),
    (0xF900, 0xFAFF, "cjk"),
    (0xFB00, 0xFB06, "latin"),
    (0xFB1D, 0xFB4F, "hebrew"),
    (0xFB50, 0xFDFF, "arabic"),
    (0xFE70, 0xFEFF, "arabic"),
    (0xFF21, 0xFF5A, "latin"),
    (0xFF66, 0xFF9F, "cjk"),
    (0xFFA0, 0xFFDC, "hangul"),
    (0x20000, 0x2FA1F, "cjk"),
];

pub(super) fn looks_garbled(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let (mut total, mut broken, mut hiragana, mut mojibake, mut transitions) = (0, 0, 0, 0, 0);
    let mut controls = 0;
    let mut script_counts: Vec<(&str, usize)> = Vec::new();
    let mut previous = None;
    for &ch in sample(&chars).into_iter().flatten() {
        if ch.is_whitespace() {
            previous = None;
            continue;
        }
        total += 1;
        let control = ch.is_control();
        controls += usize::from(control);
        broken += usize::from(ch == '\u{FFFD}' || is_private_use(ch) || control);
        hiragana += usize::from(('\u{3041}'..='\u{309F}').contains(&ch));
        mojibake += usize::from(MOJIBAKE.contains(&ch) || ('\u{FF71}'..='\u{FF9F}').contains(&ch));
        if !ch.is_alphabetic() {
            previous = None;
            continue;
        }
        let script = script_of(ch);
        if let Some(name) = script.filter(|&name| name != "latin") {
            match script_counts
                .iter_mut()
                .find(|(counted, _)| *counted == name)
            {
                Some((_, count)) => *count += 1,
                None => script_counts.push((name, 1)),
            }
        }
        if let (Some(before), Some(now)) = (previous, script)
            && before != now
            && before != "latin"
            && now != "latin"
            && !matches!((before, now), ("cjk", "hangul") | ("hangul", "cjk"))
        {
            transitions += 1;
        }
        previous = script;
    }
    if total < MIN_COUNTED_CHARS {
        return false;
    }
    let major_scripts = script_counts
        .iter()
        .filter(|(_, count)| count * 100 >= total * 3)
        .count();
    // source: https://github.com/thkt/scout/issues/750
    let mixed_script_corruption =
        controls * 100 >= total * 4 && transitions * 40 >= total && major_scripts >= 2;
    broken * 20 >= total
        || mixed_script_corruption
        || transitions * 20 >= total
        || major_scripts >= 3
        || (mojibake * 5 >= total && hiragana * 50 < total)
}

fn sample(chars: &[char]) -> Vec<&[char]> {
    if chars.len() <= FULL_SCAN_CHARS {
        return vec![chars];
    }
    let step = chars.len() / SAMPLE_COUNT;
    (0..SAMPLE_COUNT)
        .map(|k| &chars[k * step..k * step + SAMPLE_CHARS])
        .collect()
}

fn is_private_use(ch: char) -> bool {
    matches!(ch, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}' | '\u{100000}'..='\u{10FFFD}')
}

fn script_of(ch: char) -> Option<&'static str> {
    let code = u32::from(ch);
    SCRIPTS
        .iter()
        .find(|&&(start, end, _)| (start..=end).contains(&code))
        .map(|&(_, _, name)| name)
}
