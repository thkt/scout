#[cfg(test)]
mod tests;

const FULL_SCAN_CHARS: usize = 200_000;
const SAMPLE_COUNT: usize = 4;
const SAMPLE_CHARS: usize = 50_000;
const MIN_COUNTED_CHARS: usize = 80;
const MOJIBAKE: [char; 4] = ['縺', '繝', '繧', 'ｮ'];

pub(super) fn looks_garbled(text: &str) -> bool {
    let (mut total, mut broken, mut hiragana, mut mojibake, mut transitions) = (0, 0, 0, 0, 0);
    let mut controls = 0;
    let mut script_counts: Vec<(&str, usize)> = Vec::new();
    let mut previous = None;
    for ch in sample(text) {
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

fn sample(text: &str) -> impl Iterator<Item = char> + '_ {
    let mut chars = text.chars();
    let count = chars.clone().count();
    let (windows, width) = if count <= FULL_SCAN_CHARS {
        (1, count)
    } else {
        (SAMPLE_COUNT, SAMPLE_CHARS)
    };
    (0..windows).flat_map(move |index| {
        if index > 0 {
            chars.nth(count / windows - 1);
        }
        chars.clone().take(width)
    })
}

fn is_private_use(ch: char) -> bool {
    matches!(ch, '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}' | '\u{100000}'..='\u{10FFFD}')
}

fn script_of(ch: char) -> Option<&'static str> {
    Some(match u32::from(ch) {
        0x0041..=0x02AF
        | 0x1E00..=0x1EFF
        | 0x2C60..=0x2C7F
        | 0xA720..=0xA7FF
        | 0xFB00..=0xFB06
        | 0xFF21..=0xFF5A => "latin",
        0x0370..=0x03FF | 0x1F00..=0x1FFF => "greek",
        0x0400..=0x052F | 0x1C80..=0x1C8F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F => "cyrillic",
        0x0530..=0x058F => "armenian",
        0x0590..=0x05FF | 0xFB1D..=0xFB4F => "hebrew",
        0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => {
            "arabic"
        }
        0x0900..=0x097F => "devanagari",
        0x0980..=0x09FF => "bengali",
        0x0A00..=0x0A7F => "gurmukhi",
        0x0A80..=0x0AFF => "gujarati",
        0x0B00..=0x0B7F => "oriya",
        0x0B80..=0x0BFF => "tamil",
        0x0C00..=0x0C7F => "telugu",
        0x0C80..=0x0CFF => "kannada",
        0x0D00..=0x0D7F => "malayalam",
        0x0D80..=0x0DFF => "sinhala",
        0x0E00..=0x0E7F => "thai",
        0x0E80..=0x0EFF => "lao",
        0x0F00..=0x0FFF => "tibetan",
        0x1000..=0x109F => "myanmar",
        0x10A0..=0x10FF => "georgian",
        0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xFFA0..=0xFFDC => {
            "hangul"
        }
        0x1780..=0x17FF => "khmer",
        0x3040..=0x312F
        | 0x31F0..=0x31FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xF900..=0xFAFF
        | 0xFF66..=0xFF9F
        | 0x20000..=0x2FA1F => "cjk",
        _ => return None,
    })
}
