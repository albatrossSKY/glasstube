use gt_core::{LyricLine, LyricWord, LyricsDocument};

use crate::romanize::romanize_line;

/// Parses standard LRC (`[mm:ss.xx] line`) and Enhanced LRC (`<mm:ss.xx>word`) into a
/// sorted `LyricsDocument` enriched with automatic romanization and per-word timing.
pub fn parse_lrc(video_id: &str, source: &str, raw_lrc: &str) -> LyricsDocument {
    let mut lines = Vec::new();

    for raw_line in raw_lrc.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }

        // Collect one or more leading `[mm:ss.xx]` timestamps on the same line.
        let mut rest = trimmed;
        let mut timestamps = Vec::new();
        while rest.starts_with('[') {
            let Some(close_idx) = rest.find(']') else {
                break;
            };
            let tag = &rest[1..close_idx];
            if let Some(ms) = parse_timestamp_ms(tag) {
                timestamps.push(ms);
                rest = rest[close_idx + 1..].trim_start();
            } else {
                // Metadata tag like [ar:...], [ti:...], [by:...] -> skip whole line if nothing follows.
                rest = rest[close_idx + 1..].trim_start();
                if timestamps.is_empty() {
                    break;
                }
            }
        }

        if timestamps.is_empty() {
            continue;
        }

        let (clean_text, parsed_words) = parse_enhanced_words(rest);
        let romanized = romanize_line(&clean_text);

        for ts_ms in timestamps {
            lines.push(LyricLine {
                start_ms: ts_ms,
                end_ms: None,
                text: clean_text.clone(),
                words: parsed_words.clone(),
                romanized: romanized.clone(),
                translated: None,
            });
        }
    }

    lines.sort_by_key(|l| l.start_ms);

    // Fill `end_ms` from the next line and synthesize smooth per-word timing when ELRC tags are absent.
    let len = lines.len();
    for i in 0..len {
        let next_start = if i + 1 < len {
            Some(lines[i + 1].start_ms)
        } else {
            Some(lines[i].start_ms + 4_500)
        };
        lines[i].end_ms = next_start;

        if lines[i].words.is_empty() && !lines[i].text.is_empty() {
            let start = lines[i].start_ms;
            let end = next_start.unwrap_or(start + 3_500).max(start + 400);
            lines[i].words = synthesize_word_timings(&lines[i].text, start, end);
        } else if !lines[i].words.is_empty() {
            let line_end = lines[i].end_ms.unwrap_or(lines[i].start_ms + 3_000);
            let wlen = lines[i].words.len();
            for wi in 0..wlen {
                let w_end = if wi + 1 < wlen {
                    lines[i].words[wi + 1].start_ms
                } else {
                    line_end
                };
                lines[i].words[wi].end_ms = w_end.max(lines[i].words[wi].start_ms + 80);
            }
        }
    }

    let synced = !lines.is_empty();
    LyricsDocument {
        video_id: video_id.to_string(),
        source: source.to_string(),
        synced,
        is_instrumental: false,
        lines,
        raw_lrc: Some(raw_lrc.to_string()),
    }
}

/// Converts unsynced plain-text lyrics (e.g. official YTM fallback) into a `LyricsDocument`.
pub fn plain_text_to_document(video_id: &str, source: &str, plain: &str) -> LyricsDocument {
    let lines: Vec<LyricLine> = plain
        .lines()
        .map(|line| {
            let text = line.trim().to_string();
            let romanized = romanize_line(&text);
            LyricLine {
                start_ms: 0,
                end_ms: None,
                text,
                words: Vec::new(),
                romanized,
                translated: None,
            }
        })
        .collect();

    LyricsDocument {
        video_id: video_id.to_string(),
        source: source.to_string(),
        synced: false,
        is_instrumental: false,
        lines,
        raw_lrc: Some(plain.to_string()),
    }
}

/// Parses inline enhanced LRC word tags like `<00:12.34>Hello <00:12.90>world`.
fn parse_enhanced_words(input: &str) -> (String, Vec<LyricWord>) {
    if !input.contains('<') {
        return (input.trim().to_string(), Vec::new());
    }

    let mut words = Vec::new();
    let mut clean_parts = Vec::new();
    let mut rest = input;

    while let Some(open) = rest.find('<') {
        let prefix = rest[..open].trim();
        if !prefix.is_empty() {
            clean_parts.push(prefix.to_string());
        }
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('>') else {
            clean_parts.push(rest[open..].trim().to_string());
            rest = "";
            break;
        };
        let tag = &after_open[..close];
        rest = &after_open[close + 1..];

        if let Some(ts_ms) = parse_timestamp_ms(tag) {
            let next_open = rest.find('<').unwrap_or(rest.len());
            let word_text = rest[..next_open].trim();
            rest = &rest[next_open..];
            if !word_text.is_empty() {
                clean_parts.push(word_text.to_string());
                words.push(LyricWord {
                    text: word_text.to_string(),
                    start_ms: ts_ms,
                    end_ms: ts_ms + 300,
                });
            }
        }
    }

    if !rest.trim().is_empty() {
        clean_parts.push(rest.trim().to_string());
    }

    (clean_parts.join(" "), words)
}

fn synthesize_word_timings(text: &str, start_ms: u64, end_ms: u64) -> Vec<LyricWord> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    if tokens.is_empty() {
        return Vec::new();
    }
    let total_chars: usize = tokens.iter().map(|t| t.chars().count().max(1)).sum();
    let span = end_ms.saturating_sub(start_ms).max(200);
    let mut cursor = start_ms;
    let mut out = Vec::with_capacity(tokens.len());

    for (idx, tok) in tokens.iter().enumerate() {
        let weight = tok.chars().count().max(1) as u64;
        let dur = if idx + 1 == tokens.len() {
            end_ms.saturating_sub(cursor).max(80)
        } else {
            ((span * weight) / total_chars.max(1) as u64).max(60)
        };
        let w_end = (cursor + dur).min(end_ms);
        out.push(LyricWord {
            text: (*tok).to_string(),
            start_ms: cursor,
            end_ms: w_end.max(cursor + 40),
        });
        cursor = w_end;
    }
    out
}

/// Parses `mm:ss.xx`, `mm:ss.xxx`, or `mm:ss` into milliseconds.
pub fn parse_timestamp_ms(tag: &str) -> Option<u64> {
    let (mins_s, rest) = tag.trim().split_once(':')?;
    let mins: u64 = mins_s.parse().ok()?;
    let (secs_s, frac_ms) = if let Some((s, f)) = rest.split_once('.') {
        let digits = f.trim();
        let val: u64 = digits.parse().ok()?;
        let ms = match digits.len() {
            1 => val * 100,
            2 => val * 10,
            3 => val,
            _ => val / 10u64.pow((digits.len() - 3) as u32),
        };
        (s, ms)
    } else {
        (rest, 0)
    };
    let secs: u64 = secs_s.parse().ok()?;
    Some((mins * 60 + secs) * 1000 + frac_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_and_enhanced_karaoke_lrc() {
        let lrc = "\
[ti:Test Song]
[00:10.50] <00:10.50>Hello <00:11.00>Liquid <00:11.50>Glass
[00:15.00][00:30.00] Chorus line
";
        let doc = parse_lrc("vid1", "LRCLIB", lrc);
        assert!(doc.synced);
        assert_eq!(doc.lines.len(), 3);
        assert_eq!(doc.lines[0].start_ms, 10_500);
        assert_eq!(doc.lines[0].text, "Hello Liquid Glass");
        assert_eq!(doc.lines[0].words.len(), 3);
        assert_eq!(doc.lines[0].words[1].start_ms, 11_000);
        assert_eq!(doc.lines[1].start_ms, 15_000);
        assert_eq!(doc.lines[2].start_ms, 30_000);
        assert_eq!(doc.active_line_index(12_000), Some(0));
        assert_eq!(doc.active_line_index(16_000), Some(1));
    }
}
