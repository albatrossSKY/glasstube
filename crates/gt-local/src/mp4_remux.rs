use anyhow::{Result, bail};

/// Embedded metadata tags written into offline downloaded audio files.
#[derive(Debug, Clone, Default)]
pub struct AudioTagMetadata {
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub cover_art: Option<Vec<u8>>,
}

/// Parses a YouTube Music `subtitle` string (e.g. `"+44 · 1.2M plays · 03:45"` or
/// `"Song · Silent Engineer & Audiotree · Audiotree Live · 3:52"`) into a clean `(artist, album)` pair.
pub fn parse_ytm_subtitle(subtitle: &str) -> (String, Option<String>) {
    let mut parts: Vec<&str> = Vec::new();
    for raw in subtitle.split(['·', '•']) {
        let s = raw.trim();
        if s.is_empty() {
            continue;
        }
        let low = s.to_ascii_lowercase();
        if matches!(
            low.as_str(),
            "song" | "video" | "single" | "ep" | "album" | "podcast" | "episode" | "track"
        ) {
            continue;
        }
        if low.ends_with(" plays")
            || low.ends_with(" play")
            || low.ends_with(" views")
            || low.ends_with(" view")
            || low.ends_with(" listeners")
            || low.starts_with("playing from")
        {
            continue;
        }
        if is_duration_token(s) || is_year_token(s) {
            continue;
        }
        parts.push(s);
    }

    match parts.as_slice() {
        [] => (subtitle.trim().to_string(), None),
        [artist] => ((*artist).to_string(), None),
        [artist, album, ..] => ((*artist).to_string(), Some((*album).to_string())),
    }
}

fn is_duration_token(s: &str) -> bool {
    let segs: Vec<&str> = s.split(':').collect();
    if segs.len() < 2 || segs.len() > 3 {
        return false;
    }
    segs.iter()
        .all(|p| !p.is_empty() && p.len() <= 2 && p.chars().all(|c| c.is_ascii_digit()))
}

fn is_year_token(s: &str) -> bool {
    s.len() == 4
        && s.chars().all(|c| c.is_ascii_digit())
        && s.parse::<u32>().is_ok_and(|y| (1900..=2100).contains(&y))
}

/// Builds a clean, cross-platform filesystem-safe filename (`"Artist - Title.ext"`).
pub fn build_safe_audio_filename(
    artist: &str,
    title: &str,
    fallback_id: &str,
    ext: &str,
) -> String {
    let clean_artist = sanitize_filename_component(artist);
    let clean_title = sanitize_filename_component(title);

    let mut base = match (clean_artist.is_empty(), clean_title.is_empty()) {
        (false, false) => format!("{clean_artist} - {clean_title}"),
        (true, false) => clean_title,
        (false, true) => clean_artist,
        (true, true) => sanitize_filename_component(fallback_id),
    };

    if base.is_empty() {
        base = "GlassTube Track".to_string();
    }

    // Cap stem length safely so full paths stay well below Windows MAX_PATH.
    if base.chars().count() > 140 {
        base = base.chars().take(140).collect::<String>();
        base = base.trim_end_matches([' ', '.']).to_string();
    }

    // Guard against Windows reserved DOS device filenames (CON, PRN, AUX, NUL, COM1..9, LPT1..9).
    let upper = base.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        base.push_str("_track");
    }

    format!("{base}.{ext}")
}

fn sanitize_filename_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_space = false;
    for ch in raw.chars() {
        if ch.is_control() {
            continue;
        }
        let mapped = match ch {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => ' ',
            c => c,
        };
        if mapped.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(mapped);
            last_space = false;
        }
    }
    let mut clean = out.trim_matches([' ', '.']).to_string();
    while clean.contains("..") {
        clean = clean.replace("..", ".");
    }
    clean.trim_matches([' ', '.']).to_string()
}

/// Returns `true` if `data` is an ISO BMFF fragmented MP4 (such as YouTube DASH `ftypdash`).
pub fn is_fragmented_mp4(data: &[u8]) -> bool {
    if data.len() < 16 || &data[4..8] != b"ftyp" {
        return false;
    }
    if &data[8..12] == b"dash" {
        return true;
    }
    iter_boxes(data).any(|b| b.kind == *b"moof")
}

/// Returns `true` if `data` begins with an ISO BMFF `ftyp` header (`.m4a` / `.mp4`).
pub fn is_mp4_container(data: &[u8]) -> bool {
    data.len() >= 12 && &data[4..8] == b"ftyp"
}

/// Losslessly remuxes a fragmented YouTube DASH MP4 (`ftypdash` + `moov` + `moof`/`mdat` pairs)
/// into a standard fast-start non-fragmented ISO Base Media `.m4a` (`ftypM4A `) with full
/// sample tables (`stts`, `stsc`, `stsz`, `stco`) and embedded iTunes/MP4 metadata tags
/// (`©nam`, `©ART`, `aART`, `©alb`, `©too`, `covr`).
///
/// The resulting `.m4a` plays natively in Windows Media Player, macOS Finder/Music, VLC,
/// iTunes, Android, car stereos, and `symphonia`, with instant seeking and zero re-encoding.
pub fn remux_fmp4_to_standard_m4a(raw: &[u8], tags: &AudioTagMetadata) -> Result<Vec<u8>> {
    if !is_mp4_container(raw) {
        bail!("input is not an ISO BMFF / MP4 container");
    }

    let moov_box = iter_boxes(raw)
        .find(|b| b.kind == *b"moov")
        .ok_or_else(|| anyhow::anyhow!("missing moov box in MP4"))?;
    let moov_body = &raw[moov_box.payload_start..moov_box.end];

    let mut mvhd_raw = find_child_box(moov_body, *b"mvhd")
        .ok_or_else(|| anyhow::anyhow!("missing mvhd box in moov"))?
        .full_slice(moov_body)
        .to_vec();

    let (trex_def_dur, trex_def_size) = find_child_box(moov_body, *b"mvex")
        .and_then(|mvex| {
            let mvex_body = &moov_body[mvex.payload_start..mvex.end];
            find_child_box(mvex_body, *b"trex").map(|trex| {
                let p = &mvex_body[trex.payload_start..trex.end];
                if p.len() >= 20 {
                    (read_u32_be(p, 12), read_u32_be(p, 16))
                } else {
                    (0, 0)
                }
            })
        })
        .unwrap_or((0, 0));

    let trak_box = find_child_box(moov_body, *b"trak")
        .ok_or_else(|| anyhow::anyhow!("missing trak box in moov"))?;
    let trak_body = &moov_body[trak_box.payload_start..trak_box.end];

    let mut tkhd_raw = find_child_box(trak_body, *b"tkhd")
        .ok_or_else(|| anyhow::anyhow!("missing tkhd box in trak"))?
        .full_slice(trak_body)
        .to_vec();
    let edts_raw = find_child_box(trak_body, *b"edts").map(|b| b.full_slice(trak_body).to_vec());

    let mdia_box = find_child_box(trak_body, *b"mdia")
        .ok_or_else(|| anyhow::anyhow!("missing mdia box in trak"))?;
    let mdia_body = &trak_body[mdia_box.payload_start..mdia_box.end];

    let mut mdhd_raw = find_child_box(mdia_body, *b"mdhd")
        .ok_or_else(|| anyhow::anyhow!("missing mdhd box in mdia"))?
        .full_slice(mdia_body)
        .to_vec();
    let hdlr_raw = find_child_box(mdia_body, *b"hdlr")
        .ok_or_else(|| anyhow::anyhow!("missing hdlr box in mdia"))?
        .full_slice(mdia_body)
        .to_vec();

    let minf_box = find_child_box(mdia_body, *b"minf")
        .ok_or_else(|| anyhow::anyhow!("missing minf box in mdia"))?;
    let minf_body = &mdia_body[minf_box.payload_start..minf_box.end];

    let smhd_raw = find_child_box(minf_body, *b"smhd").map(|b| b.full_slice(minf_body).to_vec());
    let dinf_raw = find_child_box(minf_body, *b"dinf").map(|b| b.full_slice(minf_body).to_vec());

    let stbl_box = find_child_box(minf_body, *b"stbl")
        .ok_or_else(|| anyhow::anyhow!("missing stbl box in minf"))?;
    let stbl_body = &minf_body[stbl_box.payload_start..stbl_box.end];
    let stsd_raw = find_child_box(stbl_body, *b"stsd")
        .ok_or_else(|| anyhow::anyhow!("missing stsd box in stbl"))?
        .full_slice(stbl_body)
        .to_vec();

    // Collect all audio samples from moof + mdat pairs.
    let top_boxes: Vec<Mp4Box> = iter_boxes(raw).collect();
    let mut sample_sizes: Vec<u32> = Vec::new();
    let mut sample_durations: Vec<u32> = Vec::new();
    let mut chunks: Vec<(u32, u64)> = Vec::new(); // (samples_in_chunk, relative_offset_in_mdat)
    let mut mdat_payload: Vec<u8> = Vec::with_capacity(raw.len());

    for (idx, b) in top_boxes.iter().enumerate() {
        if b.kind != *b"moof" {
            continue;
        }
        let moof_body = &raw[b.payload_start..b.end];
        let next_mdat_payload_start = top_boxes
            .get(idx + 1)
            .filter(|nb| nb.kind == *b"mdat")
            .map(|nb| nb.payload_start);

        for traf in iter_boxes(moof_body).filter(|c| c.kind == *b"traf") {
            let traf_body = &moof_body[traf.payload_start..traf.end];
            let tfhd = parse_tfhd(traf_body, trex_def_dur, trex_def_size);

            for trun in iter_boxes(traf_body).filter(|c| c.kind == *b"trun") {
                let p = &traf_body[trun.payload_start..trun.end];
                if p.len() < 8 {
                    continue;
                }
                let flags = ((p[1] as u32) << 16) | ((p[2] as u32) << 8) | (p[3] as u32);
                let sample_count = read_u32_be(p, 4) as usize;
                let mut cursor = 8usize;

                let data_offset = if (flags & 0x000001) != 0 {
                    if cursor + 4 > p.len() {
                        bail!("truncated trun data_offset");
                    }
                    let v = read_i32_be(p, cursor);
                    cursor += 4;
                    Some(v)
                } else {
                    None
                };

                if (flags & 0x000004) != 0 {
                    cursor += 4; // first_sample_flags
                }

                let mut sample_pos: usize = match (tfhd.base_data_offset, data_offset) {
                    (Some(base), Some(off)) => (base as i64 + off as i64).max(0) as usize,
                    (Some(base), None) => base as usize,
                    (None, Some(off)) => (b.start as i64 + off as i64).max(0) as usize,
                    (None, None) => next_mdat_payload_start.ok_or_else(|| {
                        anyhow::anyhow!("trun missing data_offset and no following mdat")
                    })?,
                };

                let chunk_rel_offset = mdat_payload.len() as u64;
                let mut chunk_samples = 0u32;

                for _ in 0..sample_count {
                    let dur = if (flags & 0x000100) != 0 {
                        if cursor + 4 > p.len() {
                            bail!("truncated trun sample_duration");
                        }
                        let v = read_u32_be(p, cursor);
                        cursor += 4;
                        v
                    } else if tfhd.default_sample_duration > 0 {
                        tfhd.default_sample_duration
                    } else {
                        1024
                    };

                    let size = if (flags & 0x000200) != 0 {
                        if cursor + 4 > p.len() {
                            bail!("truncated trun sample_size");
                        }
                        let v = read_u32_be(p, cursor);
                        cursor += 4;
                        v
                    } else {
                        tfhd.default_sample_size
                    };

                    if (flags & 0x000400) != 0 {
                        cursor += 4; // sample_flags
                    }
                    if (flags & 0x000800) != 0 {
                        cursor += 4; // sample_composition_time_offset
                    }

                    let end_pos = sample_pos.saturating_add(size as usize);
                    if end_pos > raw.len() {
                        bail!(
                            "fragment sample range {sample_pos}..{end_pos} exceeds file length {}",
                            raw.len()
                        );
                    }
                    mdat_payload.extend_from_slice(&raw[sample_pos..end_pos]);
                    sample_pos = end_pos;

                    sample_sizes.push(size);
                    sample_durations.push(dur);
                    chunk_samples += 1;
                }

                if chunk_samples > 0 {
                    chunks.push((chunk_samples, chunk_rel_offset));
                }
            }
        }
    }

    if sample_sizes.is_empty() || mdat_payload.is_empty() {
        bail!("no audio samples found in fragmented MP4");
    }

    // Update duration fields in mdhd, mvhd, and tkhd to match exact collected samples.
    let total_mdhd_dur: u64 = sample_durations.iter().map(|&d| u64::from(d)).sum();
    let mdhd_timescale = read_timescale_mdhd(&mdhd_raw).unwrap_or(44_100).max(1);
    let mvhd_timescale = read_timescale_mvhd(&mvhd_raw)
        .unwrap_or(mdhd_timescale)
        .max(1);
    let total_mvhd_dur = (total_mdhd_dur * u64::from(mvhd_timescale)) / u64::from(mdhd_timescale);

    patch_mdhd_duration(&mut mdhd_raw, total_mdhd_dur);
    patch_mvhd_duration(&mut mvhd_raw, total_mvhd_dur);
    patch_tkhd_duration(&mut tkhd_raw, total_mvhd_dur);

    // Build standard non-fragmented sample tables.
    let stts = build_stts(&sample_durations);
    let stsc = build_stsc(&chunks);
    let stsz = build_stsz(&sample_sizes);
    let udta = build_udta_metadata(tags);

    let ftyp = build_standard_m4a_ftyp();

    // Pass 1: build moov with placeholder zero stco offsets to determine exact moov size.
    let zero_offsets = vec![0u32; chunks.len()];
    let moov_placeholder = assemble_moov(
        &mvhd_raw,
        &tkhd_raw,
        edts_raw.as_deref(),
        &mdhd_raw,
        &hdlr_raw,
        smhd_raw.as_deref(),
        dinf_raw.as_deref(),
        &stsd_raw,
        &stts,
        &stsc,
        &stsz,
        &build_stco(&zero_offsets),
        &udta,
    );

    let mdat_payload_start = (ftyp.len() + moov_placeholder.len() + 8) as u64;
    let real_offsets: Vec<u32> = chunks
        .iter()
        .map(|(_, rel)| {
            u32::try_from(mdat_payload_start + *rel)
                .map_err(|_| anyhow::anyhow!("audio file exceeds 4 GiB stco limit"))
        })
        .collect::<Result<Vec<_>>>()?;

    // Pass 2: rebuild moov with exact byte offsets pointing straight into the single mdat box.
    let moov = assemble_moov(
        &mvhd_raw,
        &tkhd_raw,
        edts_raw.as_deref(),
        &mdhd_raw,
        &hdlr_raw,
        smhd_raw.as_deref(),
        dinf_raw.as_deref(),
        &stsd_raw,
        &stts,
        &stsc,
        &stsz,
        &build_stco(&real_offsets),
        &udta,
    );
    debug_assert_eq!(moov.len(), moov_placeholder.len());

    let mdat_size = u32::try_from(8 + mdat_payload.len())
        .map_err(|_| anyhow::anyhow!("mdat payload exceeds 4 GiB"))?;

    let mut out = Vec::with_capacity(ftyp.len() + moov.len() + 8 + mdat_payload.len());
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&moov);
    out.extend_from_slice(&mdat_size.to_be_bytes());
    out.extend_from_slice(b"mdat");
    out.extend_from_slice(&mdat_payload);
    Ok(out)
}

#[derive(Debug, Clone, Copy)]
struct Mp4Box {
    kind: [u8; 4],
    start: usize,
    payload_start: usize,
    end: usize,
}

impl Mp4Box {
    fn full_slice<'a>(&self, buf: &'a [u8]) -> &'a [u8] {
        &buf[self.start..self.end]
    }
}

fn iter_boxes(buf: &[u8]) -> impl Iterator<Item = Mp4Box> + '_ {
    let mut pos = 0usize;
    std::iter::from_fn(move || {
        if pos + 8 > buf.len() {
            return None;
        }
        let size32 = read_u32_be(buf, pos) as usize;
        let kind: [u8; 4] = buf[pos + 4..pos + 8].try_into().ok()?;
        let (header_len, box_size) = if size32 == 1 {
            if pos + 16 > buf.len() {
                return None;
            }
            let size64 = u64::from_be_bytes(buf[pos + 8..pos + 16].try_into().ok()?) as usize;
            (16, size64)
        } else if size32 == 0 {
            (8, buf.len() - pos)
        } else {
            (8, size32)
        };
        if box_size < header_len || pos + box_size > buf.len() {
            return None;
        }
        let b = Mp4Box {
            kind,
            start: pos,
            payload_start: pos + header_len,
            end: pos + box_size,
        };
        pos += box_size;
        Some(b)
    })
}

fn find_child_box(buf: &[u8], kind: [u8; 4]) -> Option<Mp4Box> {
    iter_boxes(buf).find(|b| b.kind == kind)
}

#[derive(Debug, Default)]
struct TfhdInfo {
    base_data_offset: Option<u64>,
    default_sample_duration: u32,
    default_sample_size: u32,
}

fn parse_tfhd(traf_body: &[u8], trex_dur: u32, trex_size: u32) -> TfhdInfo {
    let mut info = TfhdInfo {
        base_data_offset: None,
        default_sample_duration: trex_dur,
        default_sample_size: trex_size,
    };
    let Some(tfhd) = find_child_box(traf_body, *b"tfhd") else {
        return info;
    };
    let p = &traf_body[tfhd.payload_start..tfhd.end];
    if p.len() < 8 {
        return info;
    }
    let flags = ((p[1] as u32) << 16) | ((p[2] as u32) << 8) | (p[3] as u32);
    let mut cur = 8usize; // version+flags (4) + track_ID (4)
    if (flags & 0x000001) != 0 && cur + 8 <= p.len() {
        info.base_data_offset = Some(u64::from_be_bytes(p[cur..cur + 8].try_into().unwrap()));
        cur += 8;
    }
    if (flags & 0x000002) != 0 && cur + 4 <= p.len() {
        cur += 4; // sample_description_index
    }
    if (flags & 0x000008) != 0 && cur + 4 <= p.len() {
        info.default_sample_duration = read_u32_be(p, cur);
        cur += 4;
    }
    if (flags & 0x000010) != 0 && cur + 4 <= p.len() {
        info.default_sample_size = read_u32_be(p, cur);
    }
    info
}

fn build_standard_m4a_ftyp() -> Vec<u8> {
    let mut payload = Vec::with_capacity(20);
    payload.extend_from_slice(b"M4A "); // major brand
    payload.extend_from_slice(&0u32.to_be_bytes()); // minor version
    payload.extend_from_slice(b"M4A ");
    payload.extend_from_slice(b"mp42");
    payload.extend_from_slice(b"isom");
    wrap_box(*b"ftyp", &payload)
}

#[allow(clippy::too_many_arguments)]
fn assemble_moov(
    mvhd: &[u8],
    tkhd: &[u8],
    edts: Option<&[u8]>,
    mdhd: &[u8],
    hdlr: &[u8],
    smhd: Option<&[u8]>,
    dinf: Option<&[u8]>,
    stsd: &[u8],
    stts: &[u8],
    stsc: &[u8],
    stsz: &[u8],
    stco: &[u8],
    udta: &[u8],
) -> Vec<u8> {
    let mut stbl_payload =
        Vec::with_capacity(stsd.len() + stts.len() + stsc.len() + stsz.len() + stco.len());
    stbl_payload.extend_from_slice(stsd);
    stbl_payload.extend_from_slice(stts);
    stbl_payload.extend_from_slice(stsc);
    stbl_payload.extend_from_slice(stsz);
    stbl_payload.extend_from_slice(stco);
    let stbl = wrap_box(*b"stbl", &stbl_payload);

    let mut minf_payload = Vec::new();
    if let Some(s) = smhd {
        minf_payload.extend_from_slice(s);
    } else {
        minf_payload.extend_from_slice(&wrap_box(*b"smhd", &[0u8; 8]));
    }
    if let Some(d) = dinf {
        minf_payload.extend_from_slice(d);
    }
    minf_payload.extend_from_slice(&stbl);
    let minf = wrap_box(*b"minf", &minf_payload);

    let mut mdia_payload = Vec::with_capacity(mdhd.len() + hdlr.len() + minf.len());
    mdia_payload.extend_from_slice(mdhd);
    mdia_payload.extend_from_slice(hdlr);
    mdia_payload.extend_from_slice(&minf);
    let mdia = wrap_box(*b"mdia", &mdia_payload);

    let mut trak_payload = Vec::with_capacity(tkhd.len() + mdia.len() + 64);
    trak_payload.extend_from_slice(tkhd);
    if let Some(e) = edts {
        trak_payload.extend_from_slice(e);
    }
    trak_payload.extend_from_slice(&mdia);
    let trak = wrap_box(*b"trak", &trak_payload);

    let mut moov_payload = Vec::with_capacity(mvhd.len() + trak.len() + udta.len());
    moov_payload.extend_from_slice(mvhd);
    moov_payload.extend_from_slice(&trak);
    moov_payload.extend_from_slice(udta);
    wrap_box(*b"moov", &moov_payload)
}

fn build_stts(durations: &[u32]) -> Vec<u8> {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for &dur in durations {
        if let Some(last) = runs.last_mut()
            && last.1 == dur
        {
            last.0 += 1;
        } else {
            runs.push((1, dur));
        }
    }
    let mut p = Vec::with_capacity(8 + runs.len() * 8);
    p.extend_from_slice(&0u32.to_be_bytes()); // version + flags
    p.extend_from_slice(&(runs.len() as u32).to_be_bytes());
    for (count, delta) in runs {
        p.extend_from_slice(&count.to_be_bytes());
        p.extend_from_slice(&delta.to_be_bytes());
    }
    wrap_box(*b"stts", &p)
}

fn build_stsc(chunks: &[(u32, u64)]) -> Vec<u8> {
    let mut entries: Vec<(u32, u32, u32)> = Vec::new();
    let mut prev_count: Option<u32> = None;
    for (idx, &(count, _)) in chunks.iter().enumerate() {
        if prev_count != Some(count) {
            entries.push(((idx + 1) as u32, count, 1));
            prev_count = Some(count);
        }
    }
    let mut p = Vec::with_capacity(8 + entries.len() * 12);
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&(entries.len() as u32).to_be_bytes());
    for (first_chunk, samples_per_chunk, sdi) in entries {
        p.extend_from_slice(&first_chunk.to_be_bytes());
        p.extend_from_slice(&samples_per_chunk.to_be_bytes());
        p.extend_from_slice(&sdi.to_be_bytes());
    }
    wrap_box(*b"stsc", &p)
}

fn build_stsz(sizes: &[u32]) -> Vec<u8> {
    let mut p = Vec::with_capacity(12 + sizes.len() * 4);
    p.extend_from_slice(&0u32.to_be_bytes()); // version + flags
    p.extend_from_slice(&0u32.to_be_bytes()); // sample_size = 0 (variable)
    p.extend_from_slice(&(sizes.len() as u32).to_be_bytes());
    for &sz in sizes {
        p.extend_from_slice(&sz.to_be_bytes());
    }
    wrap_box(*b"stsz", &p)
}

fn build_stco(offsets: &[u32]) -> Vec<u8> {
    let mut p = Vec::with_capacity(8 + offsets.len() * 4);
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&(offsets.len() as u32).to_be_bytes());
    for &off in offsets {
        p.extend_from_slice(&off.to_be_bytes());
    }
    wrap_box(*b"stco", &p)
}

fn build_udta_metadata(tags: &AudioTagMetadata) -> Vec<u8> {
    let mut ilst_payload = Vec::new();
    if !tags.title.trim().is_empty() {
        ilst_payload.extend_from_slice(&build_ilst_text([0xA9, b'n', b'a', b'm'], &tags.title));
    }
    if !tags.artist.trim().is_empty() {
        ilst_payload.extend_from_slice(&build_ilst_text([0xA9, b'A', b'R', b'T'], &tags.artist));
        ilst_payload.extend_from_slice(&build_ilst_text(*b"aART", &tags.artist));
    }
    if let Some(alb) = &tags.album
        && !alb.trim().is_empty()
    {
        ilst_payload.extend_from_slice(&build_ilst_text([0xA9, b'a', b'l', b'b'], alb));
    }
    ilst_payload.extend_from_slice(&build_ilst_text([0xA9, b't', b'o', b'o'], "GlassTube"));

    if let Some(img) = &tags.cover_art
        && img.len() >= 16
    {
        let data_type: u32 = if img.starts_with(b"\x89PNG") { 14 } else { 13 };
        let mut data_payload = Vec::with_capacity(8 + img.len());
        data_payload.extend_from_slice(&data_type.to_be_bytes());
        data_payload.extend_from_slice(&0u32.to_be_bytes());
        data_payload.extend_from_slice(img);
        let data_box = wrap_box(*b"data", &data_payload);
        ilst_payload.extend_from_slice(&wrap_box(*b"covr", &data_box));
    }

    let ilst = wrap_box(*b"ilst", &ilst_payload);

    // Standard iTunes `hdlr` inside `meta` (type = "mdir", manufacturer = "appl").
    let mut hdlr_p = Vec::with_capacity(26);
    hdlr_p.extend_from_slice(&0u32.to_be_bytes()); // version + flags
    hdlr_p.extend_from_slice(&0u32.to_be_bytes()); // pre_defined
    hdlr_p.extend_from_slice(b"mdir");
    hdlr_p.extend_from_slice(b"appl");
    hdlr_p.extend_from_slice(&[0u8; 9]); // reserved (8) + empty null-terminated name (1)
    let hdlr = wrap_box(*b"hdlr", &hdlr_p);

    let mut meta_p = Vec::with_capacity(4 + hdlr.len() + ilst.len());
    meta_p.extend_from_slice(&0u32.to_be_bytes()); // FullBox version + flags
    meta_p.extend_from_slice(&hdlr);
    meta_p.extend_from_slice(&ilst);
    let meta = wrap_box(*b"meta", &meta_p);

    wrap_box(*b"udta", &meta)
}

fn build_ilst_text(atom: [u8; 4], value: &str) -> Vec<u8> {
    let bytes = value.trim().as_bytes();
    let mut data_payload = Vec::with_capacity(8 + bytes.len());
    data_payload.extend_from_slice(&1u32.to_be_bytes()); // type = UTF-8 text
    data_payload.extend_from_slice(&0u32.to_be_bytes()); // locale
    data_payload.extend_from_slice(bytes);
    let data_box = wrap_box(*b"data", &data_payload);
    wrap_box(atom, &data_box)
}

fn wrap_box(kind: [u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = (8 + payload.len()) as u32;
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(payload);
    out
}

fn read_timescale_mvhd(mvhd: &[u8]) -> Option<u32> {
    if mvhd.len() < 28 {
        return None;
    }
    let version = mvhd[8];
    if version == 0 {
        Some(read_u32_be(mvhd, 20))
    } else if version == 1 && mvhd.len() >= 36 {
        Some(read_u32_be(mvhd, 28))
    } else {
        None
    }
}

fn read_timescale_mdhd(mdhd: &[u8]) -> Option<u32> {
    read_timescale_mvhd(mdhd)
}

fn patch_mvhd_duration(mvhd: &mut [u8], duration: u64) {
    if mvhd.len() < 28 {
        return;
    }
    let version = mvhd[8];
    if version == 0 {
        let d = duration.min(u64::from(u32::MAX)) as u32;
        mvhd[24..28].copy_from_slice(&d.to_be_bytes());
    } else if version == 1 && mvhd.len() >= 40 {
        mvhd[32..40].copy_from_slice(&duration.to_be_bytes());
    }
}

fn patch_mdhd_duration(mdhd: &mut [u8], duration: u64) {
    patch_mvhd_duration(mdhd, duration);
}

fn patch_tkhd_duration(tkhd: &mut [u8], duration: u64) {
    if tkhd.len() < 32 {
        return;
    }
    let version = tkhd[8];
    if version == 0 {
        let d = duration.min(u64::from(u32::MAX)) as u32;
        tkhd[28..32].copy_from_slice(&d.to_be_bytes());
    } else if version == 1 && tkhd.len() >= 44 {
        tkhd[36..44].copy_from_slice(&duration.to_be_bytes());
    }
}

fn read_u32_be(buf: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn read_i32_be(buf: &[u8], off: usize) -> i32 {
    i32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::file::TaggedFileExt;
    use lofty::tag::Accessor;

    #[test]
    fn parses_ytm_subtitle_into_clean_artist_and_album() {
        assert_eq!(
            parse_ytm_subtitle("+44 · 1.2M plays · 03:45"),
            ("+44".to_string(), None)
        );
        assert_eq!(
            parse_ytm_subtitle("Song · Silent Engineer & Audiotree · Audiotree Live · 3:52"),
            (
                "Silent Engineer & Audiotree".to_string(),
                Some("Audiotree Live".to_string())
            )
        );
        assert_eq!(
            parse_ytm_subtitle("The Ataris"),
            ("The Ataris".to_string(), None)
        );
    }

    #[test]
    fn builds_clean_safe_filenames() {
        assert_eq!(
            build_safe_audio_filename("+44", "Weatherman", "xEY6LIRe8D0", "m4a"),
            "+44 - Weatherman.m4a"
        );
        assert_eq!(
            build_safe_audio_filename("AC/DC", "Back: In *Black*?", "abc123", "m4a"),
            "AC DC - Back In Black.m4a"
        );
        assert_eq!(
            build_safe_audio_filename("", "CON", "id", "m4a"),
            "CON_track.m4a"
        );
    }

    #[test]
    fn remuxes_synthetic_fmp4_into_standard_tagged_m4a_readable_by_lofty() {
        // Minimal valid ftyp(dash) + moov(mvhd + mvex/trex + trak(tkhd + mdia(mdhd + hdlr + minf(smhd + dinf + stbl(stsd(mp4a)))))) + moof + mdat.
        let mut ftyp = Vec::new();
        ftyp.extend_from_slice(b"dash");
        ftyp.extend_from_slice(&0u32.to_be_bytes());
        ftyp.extend_from_slice(b"iso6mp41");
        let ftyp_box = wrap_box(*b"ftyp", &ftyp);

        let mut mvhd_p = vec![0u8; 100];
        mvhd_p[12..16].copy_from_slice(&44100u32.to_be_bytes());
        let mvhd = wrap_box(*b"mvhd", &mvhd_p);

        let mut trex_p = vec![0u8; 24];
        trex_p[4..8].copy_from_slice(&1u32.to_be_bytes());
        trex_p[12..16].copy_from_slice(&1024u32.to_be_bytes());
        let mvex = wrap_box(*b"mvex", &wrap_box(*b"trex", &trex_p));

        let mut tkhd_p = vec![0u8; 84];
        tkhd_p[3] = 3;
        tkhd_p[12..16].copy_from_slice(&1u32.to_be_bytes());
        let tkhd = wrap_box(*b"tkhd", &tkhd_p);

        let mut mdhd_p = vec![0u8; 24];
        mdhd_p[12..16].copy_from_slice(&44100u32.to_be_bytes());
        let mdhd = wrap_box(*b"mdhd", &mdhd_p);

        let mut hdlr_p = vec![0u8; 25];
        hdlr_p[8..12].copy_from_slice(b"soun");
        let hdlr = wrap_box(*b"hdlr", &hdlr_p);

        // Minimal mp4a sample entry inside stsd.
        let mut mp4a_p = vec![0u8; 28];
        mp4a_p[6..8].copy_from_slice(&1u16.to_be_bytes());
        mp4a_p[16..18].copy_from_slice(&2u16.to_be_bytes()); // channels
        mp4a_p[18..20].copy_from_slice(&16u16.to_be_bytes()); // sample size
        mp4a_p[24..26].copy_from_slice(&44100u16.to_be_bytes()); // sample rate
        let mp4a = wrap_box(*b"mp4a", &mp4a_p);
        let mut stsd_p = vec![0u8; 8];
        stsd_p[4..8].copy_from_slice(&1u32.to_be_bytes());
        stsd_p.extend_from_slice(&mp4a);
        let stsd = wrap_box(*b"stsd", &stsd_p);

        let stbl = wrap_box(*b"stbl", &stsd);
        let dref = wrap_box(
            *b"dref",
            &[
                0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 12, b'u', b'r', b'l', b' ', 0, 0, 0, 1,
            ],
        );
        let dinf = wrap_box(*b"dinf", &dref);
        let smhd = wrap_box(*b"smhd", &[0u8; 8]);
        let mut minf_p = Vec::new();
        minf_p.extend_from_slice(&smhd);
        minf_p.extend_from_slice(&dinf);
        minf_p.extend_from_slice(&stbl);
        let minf = wrap_box(*b"minf", &minf_p);

        let mut mdia_p = Vec::new();
        mdia_p.extend_from_slice(&mdhd);
        mdia_p.extend_from_slice(&hdlr);
        mdia_p.extend_from_slice(&minf);
        let mdia = wrap_box(*b"mdia", &mdia_p);

        let mut trak_p = Vec::new();
        trak_p.extend_from_slice(&tkhd);
        trak_p.extend_from_slice(&mdia);
        let trak = wrap_box(*b"trak", &trak_p);

        let mut moov_p = Vec::new();
        moov_p.extend_from_slice(&mvhd);
        moov_p.extend_from_slice(&mvex);
        moov_p.extend_from_slice(&trak);
        let moov = wrap_box(*b"moov", &moov_p);

        // Build one fragment (moof + mdat) with 3 audio frames.
        let frame_a = vec![0xAAu8; 120];
        let frame_b = vec![0xBBu8; 140];
        let frame_c = vec![0xCCu8; 100];
        let mut mdat_body = Vec::new();
        mdat_body.extend_from_slice(&frame_a);
        mdat_body.extend_from_slice(&frame_b);
        mdat_body.extend_from_slice(&frame_c);
        let mdat = wrap_box(*b"mdat", &mdat_body);

        let mfhd = wrap_box(*b"mfhd", &[0, 0, 0, 0, 0, 0, 0, 1]);
        let tfhd = wrap_box(*b"tfhd", &[0, 2, 0, 8, 0, 0, 0, 1, 0, 0, 4, 0]);
        // trun with flags 0x000201 (data_offset + sample_size), 3 samples.
        let mut trun_p = vec![0, 0, 2, 1];
        trun_p.extend_from_slice(&3u32.to_be_bytes());
        let data_off_placeholder_pos = trun_p.len();
        trun_p.extend_from_slice(&0i32.to_be_bytes());
        trun_p.extend_from_slice(&(frame_a.len() as u32).to_be_bytes());
        trun_p.extend_from_slice(&(frame_b.len() as u32).to_be_bytes());
        trun_p.extend_from_slice(&(frame_c.len() as u32).to_be_bytes());
        let trun_len = 8 + trun_p.len();
        let moof_size = 8 + mfhd.len() + 8 + tfhd.len() + trun_len;
        let data_offset = (moof_size + 8) as i32;
        trun_p[data_off_placeholder_pos..data_off_placeholder_pos + 4]
            .copy_from_slice(&data_offset.to_be_bytes());
        let trun = wrap_box(*b"trun", &trun_p);
        let mut traf_p = Vec::new();
        traf_p.extend_from_slice(&tfhd);
        traf_p.extend_from_slice(&trun);
        let traf = wrap_box(*b"traf", &traf_p);
        let mut moof_p = Vec::new();
        moof_p.extend_from_slice(&mfhd);
        moof_p.extend_from_slice(&traf);
        let moof = wrap_box(*b"moof", &moof_p);

        let mut raw = Vec::new();
        raw.extend_from_slice(&ftyp_box);
        raw.extend_from_slice(&moov);
        raw.extend_from_slice(&moof);
        raw.extend_from_slice(&mdat);

        assert!(is_fragmented_mp4(&raw));

        let tags = AudioTagMetadata {
            title: "Weatherman".into(),
            artist: "+44".into(),
            album: Some("When Your Heart Stops Beating".into()),
            cover_art: None,
        };

        let out = remux_fmp4_to_standard_m4a(&raw, &tags).expect("remux fMP4 to M4A");
        assert!(!is_fragmented_mp4(&out));
        assert_eq!(&out[8..12], b"M4A ");

        // Verify lofty reads our remuxed M4A and extracts exact tags!
        let mut cursor = std::io::Cursor::new(out);
        let tagged = lofty::probe::Probe::new(&mut cursor)
            .guess_file_type()
            .expect("guess file type")
            .read()
            .expect("lofty read remuxed m4a");
        let tag = tagged.primary_tag().expect("primary MP4 tag");
        assert_eq!(tag.title().as_deref(), Some("Weatherman"));
        assert_eq!(tag.artist().as_deref(), Some("+44"));
        assert_eq!(
            tag.album().as_deref(),
            Some("When Your Heart Stops Beating")
        );
    }
}
