use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::thread;
use std::time::Duration;

use quick_xml::events::Event;
use quick_xml::reader::Reader;
use serde_json::Value;
use tempfile::tempdir;
use whixpi_core::{
    ContentMode, DmmDocument, OutputFormat, ProcessingMetadata, SentenceRecord, SourceMetadata,
    StageRecord, TimingOverrides, ValidationSummary, WarningRecord, WordRecord,
};
use whixpi_export::{export_all, export_single, write_dmm_package};
use zip::{CompressionMethod, ZipArchive};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
const TURKISH_CHARS: [char; 7] = ['İ', 'ı', 'Ş', 'Ğ', 'Ç', 'Ö', 'Ü'];

const ALL_FORMATS: [OutputFormat; 11] = [
    OutputFormat::DmmPackage,
    OutputFormat::SentenceSrt,
    OutputFormat::WordSrt,
    OutputFormat::PlainTxt,
    OutputFormat::TimedTxt,
    OutputFormat::Vtt,
    OutputFormat::AssKaraoke,
    OutputFormat::Lrc,
    OutputFormat::Markdown,
    OutputFormat::Docx,
    OutputFormat::Odt,
];

const EXPECTED_EXPORT_FILES: usize = 13;
const EXPECTED_CSV_HEADERS: [&str; 6] = [
    "id",
    "word",
    "start",
    "end",
    "alignment_score",
    "timing_status",
];
const EXPECTED_ASS_STYLE_COLUMNS: usize = 23;
const EXPECTED_ASS_EVENT_COLUMNS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedCue {
    index: usize,
    start_ms: u64,
    end_ms: u64,
    start_raw: String,
    end_raw: String,
    lines: Vec<String>,
}

fn base_doc(file_name: &str, duration_seconds: Option<f64>) -> DmmDocument {
    let mut stages = BTreeMap::new();
    stages.insert(
        "decode".to_string(),
        StageRecord {
            status: "success".to_string(),
            code: None,
            message: None,
            duration_ms: Some(45),
        },
    );
    stages.insert(
        "asr_align".to_string(),
        StageRecord {
            status: "success".to_string(),
            code: None,
            message: None,
            duration_ms: Some(180),
        },
    );

    DmmDocument {
        schema_version: "1.0".to_string(),
        source: SourceMetadata {
            file_name: file_name.to_string(),
            language: "tr".to_string(),
            duration_seconds,
        },
        status: "success".to_string(),
        warnings: Vec::new(),
        stages,
        processing: ProcessingMetadata {
            language: "tr".to_string(),
            model_name: "qitv-asr-tr-parakeet".to_string(),
            content_mode: "video".to_string(),
            vram_profile: Some("auto".to_string()),
            bridge_ms: 100,
            word_bridge_ms: 50,
            max_lines: "2".to_string(),
            max_words: "0".to_string(),
            base_limit: 75,
            alignment_engine: "omniasr-ctc-300m-int8".to_string(),
            device: "cpu".to_string(),
            cuda_available: false,
            ffmpeg_source: "symphonia_native".to_string(),
            ffmpeg_executable: "symphonia_native".to_string(),
            gpu_name: None,
            compute_type: Some("int8".to_string()),
        },
        sentences: Vec::new(),
        words: Vec::new(),
        validation: ValidationSummary::default(),
    }
}

fn read_text_no_bom(path: &Path) -> std::result::Result<String, Box<dyn std::error::Error>> {
    let bytes = fs::read(path)?;
    assert!(
        !bytes.starts_with(&UTF8_BOM),
        "UTF-8 BOM detected in {}",
        path.display()
    );
    let text = String::from_utf8(bytes)?;
    assert!(
        !text.starts_with('\u{FEFF}'),
        "leading U+FEFF detected in {}",
        path.display()
    );
    Ok(text)
}

fn parse_fixed_digits(s: &str, expected_len: usize) -> std::result::Result<u64, String> {
    if s.len() != expected_len || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("expected {expected_len} ASCII digits, got '{s}'"));
    }
    s.parse::<u64>()
        .map_err(|e| format!("failed to parse '{s}': {e}"))
}

fn parse_hms_ms(ts: &str, sep: char) -> std::result::Result<u64, String> {
    let bytes = ts.as_bytes();
    if bytes.len() != 12
        || bytes.get(2) != Some(&b':')
        || bytes.get(5) != Some(&b':')
        || bytes.get(8) != Some(&(sep as u8))
    {
        return Err(format!("invalid HH:MM:SS{sep}mmm timestamp: '{ts}'"));
    }
    let hh = parse_fixed_digits(&ts[0..2], 2)?;
    let mm = parse_fixed_digits(&ts[3..5], 2)?;
    let ss = parse_fixed_digits(&ts[6..8], 2)?;
    let ms = parse_fixed_digits(&ts[9..12], 3)?;
    if mm >= 60 || ss >= 60 || ms >= 1000 {
        return Err(format!("timestamp component out of range: '{ts}'"));
    }
    Ok(hh * 3_600_000 + mm * 60_000 + ss * 1_000 + ms)
}

fn parse_srt_cues(raw: &str) -> std::result::Result<Vec<ParsedCue>, String> {
    parse_indexed_cues(raw, ',')
}

fn parse_vtt_cues(raw: &str) -> std::result::Result<Vec<ParsedCue>, String> {
    let body = raw
        .strip_prefix("WEBVTT\n\n")
        .ok_or_else(|| "VTT must begin with exact 'WEBVTT\\n\\n'".to_string())?;
    parse_indexed_cues(body, '.')
}

fn parse_indexed_cues(raw: &str, sep: char) -> std::result::Result<Vec<ParsedCue>, String> {
    if raw.contains('\r') {
        return Err("unexpected CR character in subtitle output".to_string());
    }
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    if !raw.ends_with("\n\n") {
        return Err("subtitle file must end with blank-line separator".to_string());
    }
    let trimmed = &raw[..raw.len() - 2];
    let mut cues = Vec::new();
    for block in trimmed.split("\n\n") {
        let mut lines = block.split('\n');
        let idx_line = lines
            .next()
            .ok_or_else(|| "cue block missing index line".to_string())?;
        let index = idx_line
            .parse::<usize>()
            .map_err(|e| format!("invalid cue index '{idx_line}': {e}"))?;
        let timing_line = lines
            .next()
            .ok_or_else(|| format!("cue {index} missing timing line"))?;
        let (start_raw, end_raw) = timing_line
            .split_once(" --> ")
            .ok_or_else(|| format!("cue {index} missing ' --> ' in '{timing_line}'"))?;
        let start_ms = parse_hms_ms(start_raw, sep)?;
        let end_ms = parse_hms_ms(end_raw, sep)?;
        let payload: Vec<String> = lines.map(ToOwned::to_owned).collect();
        if payload.is_empty() || payload.iter().any(|l| l.is_empty()) {
            return Err(format!("cue {index} contains empty payload line"));
        }
        cues.push(ParsedCue {
            index,
            start_ms,
            end_ms,
            start_raw: start_raw.to_string(),
            end_raw: end_raw.to_string(),
            lines: payload,
        });
    }
    Ok(cues)
}

fn parse_ass_ts_cs(ts: &str) -> std::result::Result<u64, String> {
    let parts: Vec<&str> = ts.split(':').collect();
    if parts.len() != 3 {
        return Err(format!("invalid ASS timestamp '{ts}'"));
    }
    if parts[0].is_empty() || !parts[0].bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid ASS hour '{ts}'"));
    }
    let hh = parts[0]
        .parse::<u64>()
        .map_err(|e| format!("invalid ASS hour in '{ts}': {e}"))?;
    let mm = parse_fixed_digits(parts[1], 2)?;
    let (ss_str, cs_str) = parts[2]
        .split_once('.')
        .ok_or_else(|| format!("ASS timestamp missing '.' in '{ts}'"))?;
    let ss = parse_fixed_digits(ss_str, 2)?;
    let cs = parse_fixed_digits(cs_str, 2)?;
    if mm >= 60 || ss >= 60 || cs >= 100 {
        return Err(format!("ASS timestamp component out of range: '{ts}'"));
    }
    Ok(hh * 360_000 + mm * 6_000 + ss * 100 + cs)
}

/// Extracts all `{\kN}` / `{\kfN}` durations in centiseconds and verifies no stray `{`/`}` exist.
fn extract_ass_karaoke_tags(text: &str) -> std::result::Result<(u64, String), String> {
    let mut total_cs = 0u64;
    let mut stripped = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let before = &rest[..open];
        if before.contains('}') {
            return Err(format!("unmatched '}}' before tag in '{text}'"));
        }
        stripped.push_str(before);
        let after_open = &rest[open + 1..];
        let close = after_open
            .find('}')
            .ok_or_else(|| format!("unclosed '{{' in '{text}'"))?;
        let tag = &after_open[..close];
        let digits = tag
            .strip_prefix(r"\kf")
            .or_else(|| tag.strip_prefix(r"\k"))
            .ok_or_else(|| format!("unexpected ASS override tag '{{{tag}}}'"))?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("non-numeric karaoke tag '{{{tag}}}'"));
        }
        let val = digits
            .parse::<u64>()
            .map_err(|e| format!("bad karaoke duration '{digits}': {e}"))?;
        total_cs = total_cs.saturating_add(val);
        rest = &after_open[close + 1..];
    }
    if rest.contains('}') {
        return Err(format!("unmatched '}}' in '{text}'"));
    }
    stripped.push_str(rest);
    Ok((total_cs, stripped))
}

fn parse_lrc_ts_cs(bracketed: &str) -> std::result::Result<u64, String> {
    let (mm_str, rest) = bracketed
        .split_once(':')
        .ok_or_else(|| format!("LRC timestamp missing ':' in '{bracketed}'"))?;
    if mm_str.len() < 2 || !mm_str.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid LRC minutes in '{bracketed}'"));
    }
    let (ss_str, cs_str) = rest
        .split_once('.')
        .ok_or_else(|| format!("LRC timestamp missing '.' in '{bracketed}'"))?;
    let mm = mm_str
        .parse::<u64>()
        .map_err(|e| format!("invalid LRC minutes '{mm_str}': {e}"))?;
    let ss = parse_fixed_digits(ss_str, 2)?;
    let cs = parse_fixed_digits(cs_str, 2)?;
    if ss >= 60 || cs >= 100 {
        return Err(format!(
            "LRC timestamp component out of range: '{bracketed}'"
        ));
    }
    Ok(mm * 6_000 + ss * 100 + cs)
}

fn parse_xml_strict_and_extract_text(
    xml: &str,
) -> std::result::Result<String, Box<dyn std::error::Error>> {
    assert!(
        !xml.as_bytes().starts_with(&UTF8_BOM),
        "XML entry must not start with UTF-8 BOM"
    );
    let mut reader = Reader::from_str(xml);
    reader.config_mut().check_end_names = true;
    let mut extracted = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Text(e)) => {
                extracted.push_str(e.as_ref());
            }
            Ok(Event::GeneralRef(e)) => match e.as_ref() {
                "lt" => extracted.push('<'),
                "gt" => extracted.push('>'),
                "amp" => extracted.push('&'),
                "quot" => extracted.push('"'),
                "apos" => extracted.push('\''),
                other => {
                    if let Some(ch) = e.resolve_char_ref()? {
                        extracted.push(ch);
                    } else {
                        return Err(format!("unexpected XML entity &{other};").into());
                    }
                }
            },
            Ok(Event::Eof) => return Ok(extracted),
            Ok(_) => {}
            Err(err) => {
                return Err(format!("malformed XML at {}: {err}", reader.buffer_position()).into());
            }
        }
    }
}

fn assert_zip_entries_dos_epoch(path: &Path) -> TestResult {
    let mut archive = ZipArchive::new(fs::File::open(path)?)?;
    for idx in 0..archive.len() {
        let entry = archive.by_index(idx)?;
        let name = entry.name()?.into_owned();
        let dt = entry
            .last_modified()
            .ok_or_else(|| format!("missing DOS timestamp on ZIP entry '{name}'"))?;
        assert_eq!(
            (
                dt.year(),
                dt.month(),
                dt.day(),
                dt.hour(),
                dt.minute(),
                dt.second()
            ),
            (1980, 1, 1, 0, 0, 0),
            "non-deterministic ZIP timestamp on {name} in {}",
            path.display()
        );
    }
    Ok(())
}

// ============================================================================
// Group A: DaVinci Resolve / Premiere / CapCut `.srt`
// ============================================================================

#[test]
fn srt_resolve_premiere_capcut_cue_syntax_sequential_index_and_no_overlap() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("nle_timeline");
    let mut doc = base_doc("resolve_kurgu.mp4", Some(11.4));
    doc.sentences = vec![
        SentenceRecord {
            id: 10,
            text: "Birinci sahne açılıyor.\nMikrofon testi tamam.".to_string(),
            start: Some(0.0),
            end: Some(2.4),
            speaker: None,
        },
        SentenceRecord {
            id: 20,
            text: "İkinci sahne hemen başlıyor.".to_string(),
            start: Some(2.4), // touching boundary allowed (end <= next.start)
            end: Some(5.0),
            speaker: None,
        },
        SentenceRecord {
            id: 30,
            text: "Geçersiz ters cue atlanmalı.".to_string(),
            start: Some(7.0),
            end: Some(6.0),
            speaker: None,
        },
        SentenceRecord {
            id: 40,
            text: "Üçüncü sahne kapanış cümlesi.".to_string(),
            start: Some(8.25),
            end: Some(11.4),
            speaker: None,
        },
    ];

    let out = export_single(&doc, OutputFormat::SentenceSrt, &stem)?;
    let raw = read_text_no_bom(&out[0])?;
    let cues = parse_srt_cues(&raw)?;
    assert_eq!(cues.len(), 3);

    for (pos, cue) in cues.iter().enumerate() {
        assert_eq!(cue.index, pos + 1, "SRT indices must be contiguous 1-based");
        assert!(
            cue.start_ms < cue.end_ms,
            "cue {} duration must be > 0",
            cue.index
        );
        if pos > 0 {
            assert!(
                cues[pos - 1].end_ms <= cue.start_ms,
                "cue {} overlaps cue {}",
                cue.index,
                cues[pos - 1].index
            );
        }
    }
    assert_eq!(cues[0].lines.len(), 2);
    assert_eq!(cues[0].start_raw, "00:00:00,000");
    assert_eq!(cues[0].end_raw, "00:00:02,400");
    assert_eq!(cues[2].start_raw, "00:00:08,250");
    assert_eq!(cues[2].end_raw, "00:00:11,400");
    Ok(())
}

#[test]
fn srt_netflix_tr_film_mode_two_lines_42_cpl_and_duration_bounds() -> TestResult {
    let preset = ContentMode::Film.preset();
    assert_eq!(preset.subtitle_max_lines, 2);
    assert_eq!(preset.subtitle_max_cpl, 42);
    assert_eq!(preset.min_duration_ms, 833);
    assert_eq!(preset.max_duration_ms, 7000);
    assert_eq!(preset.min_gap_ms, 84);

    let dir = tempdir()?;
    let stem = dir.path().join("netflix_film_tr");
    let mut doc = base_doc("turkce_film.mov", Some(12.0));
    doc.processing.content_mode = "film".to_string();
    doc.processing.max_lines = preset.subtitle_max_lines.to_string();
    doc.processing.base_limit = preset.base_char_limit;
    // All lines carry Turkish multi-byte UTF-8 letters while staying <= 42 Unicode chars.
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "İstanbul şehrinin ışıkları göğü aydınlattı\nçağrı merkezinde ekip sessizce bekledi."
                .to_string(),
            start: Some(0.0),
            end: Some(5.2),
            speaker: None,
        },
        SentenceRecord {
            id: 2,
            text: "Öğretmen şaşkınlıkla dışarıya baktı.".to_string(),
            start: Some(5.3),
            end: Some(7.8),
            speaker: None,
        },
        SentenceRecord {
            id: 3,
            text: "Üçüncü kapı açıldığında herkes rahatladı.".to_string(),
            start: Some(8.0),
            end: Some(11.5),
            speaker: None,
        },
    ];

    let out = export_single(&doc, OutputFormat::SentenceSrt, &stem)?;
    let cues = parse_srt_cues(&read_text_no_bom(&out[0])?)?;
    assert_eq!(cues.len(), 3);

    for (i, cue) in cues.iter().enumerate() {
        assert!(
            cue.lines.len() <= preset.subtitle_max_lines,
            "cue {} exceeded {} lines",
            cue.index,
            preset.subtitle_max_lines
        );
        for line in &cue.lines {
            let char_len = line.chars().count();
            assert!(
                char_len <= preset.subtitle_max_cpl,
                "cue {} line '{line}' is {char_len} chars (> {})",
                cue.index,
                preset.subtitle_max_cpl
            );
        }
        let dur_ms = cue.end_ms - cue.start_ms;
        assert!(
            dur_ms >= preset.min_duration_ms,
            "cue {} too short: {dur_ms}ms",
            cue.index
        );
        assert!(
            dur_ms <= preset.max_duration_ms,
            "cue {} too long: {dur_ms}ms",
            cue.index
        );
        let text_chars = cue.lines.iter().map(|l| l.chars().count()).sum::<usize>();
        let cps = (text_chars as f64) / ((dur_ms as f64) / 1000.0);
        assert!(
            cps <= f64::from(preset.subtitle_max_cps),
            "cue {} CPS {cps:.2} > {}",
            cue.index,
            preset.subtitle_max_cps
        );
        if i > 0 {
            let gap_ms = cue.start_ms.saturating_sub(cues[i - 1].end_ms);
            assert!(
                gap_ms >= preset.min_gap_ms,
                "gap before cue {} is {gap_ms}ms",
                cue.index
            );
        }
    }
    Ok(())
}

#[test]
fn srt_reels_single_line_mode_preserves_one_line_cues_and_boundaries() -> TestResult {
    let preset = ContentMode::Video
        .preset()
        .with_overrides(&TimingOverrides {
            max_lines: Some(1),
            ..TimingOverrides::default()
        });
    assert_eq!(preset.subtitle_max_lines, 1);
    assert_eq!(preset.subtitle_max_cpl, 42);

    let dir = tempdir()?;
    let stem = dir.path().join("reels_1line");
    let mut doc = base_doc("reels_vertical.mp4", Some(6.0));
    doc.processing.max_lines = "1".to_string();
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "Bugün üç hızlı ipucu paylaşıyorum.".to_string(),
            start: Some(0.0),
            end: Some(2.1),
            speaker: None,
        },
        SentenceRecord {
            id: 2,
            text: "Birincisi: sade kadraj seçin.".to_string(),
            start: Some(2.2),
            end: Some(4.0),
            speaker: None,
        },
        SentenceRecord {
            id: 3,
            text: "İkincisi: net bir ses kaydedin.".to_string(),
            start: Some(4.1),
            end: Some(6.0),
            speaker: None,
        },
    ];

    let out = export_single(&doc, OutputFormat::SentenceSrt, &stem)?;
    let cues = parse_srt_cues(&read_text_no_bom(&out[0])?)?;
    assert_eq!(cues.len(), 3);
    for (i, cue) in cues.iter().enumerate() {
        assert_eq!(cue.lines.len(), 1, "Reels mode must emit 1 line per cue");
        assert!(cue.lines[0].chars().count() <= preset.subtitle_max_cpl);
        if i > 0 {
            assert!(cues[i - 1].end_ms <= cue.start_ms);
        }
    }
    Ok(())
}

#[test]
fn srt_word_level_excludes_non_timed_words_and_reindexes_sequentially() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("word_srt_strict");
    let mut doc = base_doc("kelime.wav", Some(4.0));
    doc.words = vec![
        WordRecord::from_raw(1, "Başlangıç".into(), Some(0.0), Some(0.4), Some(0.95)),
        WordRecord::from_raw(2, "eksik-bas".into(), None, Some(0.6), None),
        WordRecord::from_raw(3, "eksik-bit".into(), Some(0.7), None, None),
        WordRecord::from_raw(4, "ikisi-yok".into(), None, None, None),
        WordRecord::from_raw(5, "ters".into(), Some(1.5), Some(1.0), Some(0.5)),
        WordRecord::from_raw(6, "negatif".into(), Some(-0.2), Some(0.3), Some(0.5)),
        WordRecord::from_raw(7, "nan".into(), Some(f64::NAN), Some(1.4), None),
        WordRecord::from_raw(8, "inf".into(), Some(1.5), Some(f64::INFINITY), None),
        WordRecord::from_raw(9, "İstanbul".into(), Some(1.6), Some(2.2), Some(0.92)),
        WordRecord::from_raw(10, "Şehir".into(), Some(2.3), Some(3.0), Some(0.91)),
    ];

    let out = export_single(&doc, OutputFormat::WordSrt, &stem)?;
    let cues = parse_srt_cues(&read_text_no_bom(&out[0])?)?;
    assert_eq!(cues.len(), 3);
    let words: Vec<&str> = cues.iter().map(|c| c.lines[0].as_str()).collect();
    assert_eq!(words, vec!["Başlangıç", "İstanbul", "Şehir"]);
    for (i, cue) in cues.iter().enumerate() {
        assert_eq!(cue.index, i + 1);
        assert!(cue.start_ms < cue.end_ms);
        if i > 0 {
            assert!(cues[i - 1].end_ms <= cue.start_ms);
        }
    }
    Ok(())
}

#[test]
fn srt_boundary_timestamps_rollover_and_99h_clamp() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("srt_boundaries");
    let mut doc = base_doc("long.mkv", Some(360_000.0));
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "Sıfır noktası.".to_string(),
            start: Some(0.0),
            end: Some(59.9996), // rounds to 00:01:00,000
            speaker: None,
        },
        SentenceRecord {
            id: 2,
            text: "Saat devri.".to_string(),
            start: Some(3599.9996), // rounds to 01:00:00,000
            end: Some(3601.234),
            speaker: None,
        },
        SentenceRecord {
            id: 3,
            text: "Tavan kırpma.".to_string(),
            start: Some(359_999.0),
            end: Some(360_005.5), // clamped to 99:59:59,999
            speaker: None,
        },
    ];

    let out = export_single(&doc, OutputFormat::SentenceSrt, &stem)?;
    let cues = parse_srt_cues(&read_text_no_bom(&out[0])?)?;
    assert_eq!(cues.len(), 3);
    assert_eq!(cues[0].start_raw, "00:00:00,000");
    assert_eq!(cues[0].end_raw, "00:01:00,000");
    assert_eq!(cues[1].start_raw, "01:00:00,000");
    assert_eq!(cues[1].end_raw, "01:00:01,234");
    assert_eq!(cues[2].start_raw, "99:59:59,000");
    assert_eq!(cues[2].end_raw, "99:59:59,999");
    Ok(())
}

// ============================================================================
// Group B: YouTube `.vtt`
// ============================================================================

#[test]
fn vtt_youtube_header_blank_separator_dot_timestamps_and_no_bom() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("youtube_vtt");
    let mut doc = base_doc("youtube_video.mp4", Some(6.5));
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "Merhaba YouTube izleyicileri.".to_string(),
            start: Some(0.0),
            end: Some(2.456),
            speaker: Some("Sunucu".to_string()),
        },
        SentenceRecord {
            id: 2,
            text: "İkinci bölümde derinleşiyoruz.".to_string(),
            start: Some(2.6),
            end: Some(6.5),
            speaker: None,
        },
    ];

    let out = export_single(&doc, OutputFormat::Vtt, &stem)?;
    let raw = read_text_no_bom(&out[0])?;
    let mut lines = raw.lines();
    assert_eq!(lines.next(), Some("WEBVTT"));
    assert_eq!(lines.next(), Some(""));

    let cues = parse_vtt_cues(&raw)?;
    assert_eq!(cues.len(), 2);
    assert_eq!(cues[0].index, 1);
    assert_eq!(cues[0].start_raw, "00:00:00.000");
    assert_eq!(cues[0].end_raw, "00:00:02.456");
    assert!(!cues[0].start_raw.contains(','));
    assert!(!cues[0].end_raw.contains(','));
    assert!(cues[0].end_ms <= cues[1].start_ms);
    assert_eq!(cues[0].lines[0], "<v Sunucu>Merhaba YouTube izleyicileri.");
    assert_eq!(cues[1].lines[0], "İkinci bölümde derinleşiyoruz.");
    Ok(())
}

#[test]
fn vtt_neutralizes_arrow_spoofing_and_speaker_angle_brackets() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("vtt_sanitize");
    let mut doc = base_doc("sanitize.mp4", Some(3.0));
    doc.sentences = vec![SentenceRecord {
        id: 1,
        text: "A --> B\r\nİıŞĞÇÖÜ".to_string(),
        start: Some(0.1),
        end: Some(2.9),
        speaker: Some("<Konuşmacı>".to_string()),
    }];

    let out = export_single(&doc, OutputFormat::Vtt, &stem)?;
    let raw = read_text_no_bom(&out[0])?;
    let cues = parse_vtt_cues(&raw)?;
    assert_eq!(cues.len(), 1);
    assert_eq!(cues[0].lines, vec!["<v Konuşmacı>A -&gt; B", "İıŞĞÇÖÜ"]);
    assert!(!cues[0].lines[0].contains("-->"));
    Ok(())
}

#[test]
fn vtt_skips_invalid_and_missing_span_sentences_and_handles_hour_rollover() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("vtt_edges");
    let mut doc = base_doc("edges.mp4", Some(3605.0));
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "Eksik başlangıç.".to_string(),
            start: None,
            end: Some(1.0),
            speaker: None,
        },
        SentenceRecord {
            id: 2,
            text: "Ters aralık.".to_string(),
            start: Some(2.0),
            end: Some(1.0),
            speaker: None,
        },
        SentenceRecord {
            id: 3,
            text: "Bir saat sınırı.".to_string(),
            start: Some(3599.9996),
            end: Some(3602.5),
            speaker: None,
        },
    ];

    let out = export_single(&doc, OutputFormat::Vtt, &stem)?;
    let cues = parse_vtt_cues(&read_text_no_bom(&out[0])?)?;
    assert_eq!(cues.len(), 1);
    assert_eq!(cues[0].index, 1);
    assert_eq!(cues[0].start_raw, "01:00:00.000");
    assert_eq!(cues[0].end_raw, "01:00:02.500");
    Ok(())
}

#[test]
fn vtt_html_escapes_lt_gt_amp_in_cue_text_and_speaker() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("vtt_html_escape");
    let mut doc = base_doc("html_escape.mp4", Some(2.0));
    doc.sentences = vec![SentenceRecord {
        id: 1,
        text: "x < y & z > 0".to_string(),
        start: Some(0.0),
        end: Some(2.0),
        speaker: Some("A&B".to_string()),
    }];

    let out = export_single(&doc, OutputFormat::Vtt, &stem)?;
    let raw = read_text_no_bom(&out[0])?;
    let cues = parse_vtt_cues(&raw)?;
    assert_eq!(cues[0].lines[0], "<v A&amp;B>x &lt; y &amp; z &gt; 0");
    Ok(())
}

// ============================================================================
// Group C: Aegisub `.ass` Karaoke
// ============================================================================

#[test]
fn ass_sections_header_order_and_style_field_counts() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("aegisub_sections");
    let mut doc = base_doc("karaoke.mp4", Some(3.0));
    doc.sentences = vec![SentenceRecord {
        id: 1,
        text: "Şarkı sözü başlıyor.".to_string(),
        start: Some(0.0),
        end: Some(2.0),
        speaker: None,
    }];

    let out = export_single(&doc, OutputFormat::AssKaraoke, &stem)?;
    let raw = read_text_no_bom(&out[0])?;

    let pos_info = raw.find("[Script Info]").ok_or("missing [Script Info]")?;
    let pos_styles = raw.find("[V4+ Styles]").ok_or("missing [V4+ Styles]")?;
    let pos_events = raw.find("[Events]").ok_or("missing [Events]")?;
    assert!(pos_info < pos_styles && pos_styles < pos_events);
    assert!(raw.contains("ScriptType: v4.00+\n"));
    assert!(raw.contains("PlayResX: 1920\n"));
    assert!(raw.contains("PlayResY: 1080\n"));

    let styles_section = &raw[pos_styles..pos_events];
    let style_fmt = styles_section
        .lines()
        .find_map(|l| l.strip_prefix("Format: "))
        .ok_or("missing [V4+ Styles] Format line")?;
    let style_def = styles_section
        .lines()
        .find_map(|l| l.strip_prefix("Style: "))
        .ok_or("missing Style: Default line")?;
    assert_eq!(style_fmt.split(',').count(), EXPECTED_ASS_STYLE_COLUMNS);
    assert_eq!(style_def.split(',').count(), EXPECTED_ASS_STYLE_COLUMNS);
    assert!(style_def.starts_with("Default,"));

    let events_section = &raw[pos_events..];
    let events_fmt = events_section
        .lines()
        .find_map(|l| l.strip_prefix("Format: "))
        .ok_or("missing [Events] Format line")?;
    assert_eq!(events_fmt.split(',').count(), EXPECTED_ASS_EVENT_COLUMNS);
    Ok(())
}

#[test]
fn ass_dialogue_lines_have_exact_10_columns_and_valid_timestamps() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("aegisub_cols");
    let mut doc = base_doc("cols.mp4", Some(3665.0));
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "Virgüllü, metin, sütun sayısını bozmaz.".to_string(),
            start: Some(0.0),
            end: Some(2.5),
            speaker: Some("Ali, Veli".to_string()),
        },
        SentenceRecord {
            id: 2,
            text: "İkinci, satır, bir saat sonra.".to_string(),
            start: Some(3661.25),
            end: Some(3664.75),
            speaker: Some("Ayşe, {Konuk}".to_string()),
        },
    ];

    let out = export_single(&doc, OutputFormat::AssKaraoke, &stem)?;
    let raw = read_text_no_bom(&out[0])?;
    let dialogues: Vec<&str> = raw
        .lines()
        .filter_map(|l| l.strip_prefix("Dialogue: "))
        .collect();
    assert_eq!(dialogues.len(), 2);

    for d in &dialogues {
        let cols: Vec<&str> = d.splitn(EXPECTED_ASS_EVENT_COLUMNS, ',').collect();
        assert_eq!(
            cols.len(),
            EXPECTED_ASS_EVENT_COLUMNS,
            "bad Dialogue cols: {d}"
        );
        assert_eq!(cols[0], "0");
        let start_cs = parse_ass_ts_cs(cols[1])?;
        let end_cs = parse_ass_ts_cs(cols[2])?;
        assert!(start_cs <= end_cs);
        assert_eq!(cols[3], "Default");
        assert!(!cols[4].contains(','));
        assert!(!cols[4].contains('{') && !cols[4].contains('}'));
    }
    assert!(dialogues[0].contains(",Ali; Veli,"));
    assert!(dialogues[1].contains(",1:01:01.25,1:01:04.75,Default,Ayşe; (Konuk),"));
    Ok(())
}

#[test]
fn ass_karaoke_kf_and_k_sum_matches_line_duration_for_non_overlapping_words() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("aegisub_karaoke_sum");
    let mut doc = base_doc("karaoke_sync.mp4", Some(6.0));
    doc.sentences = vec![SentenceRecord {
        id: 1,
        text: "Bir iki üç".to_string(),
        start: Some(0.0),
        end: Some(2.0),
        speaker: None,
    }];
    doc.words = vec![
        WordRecord::from_raw(1, "Bir".into(), Some(0.00), Some(0.40), Some(0.95)),
        WordRecord::from_raw(2, "iki".into(), Some(0.55), Some(1.05), Some(0.94)), // 15 cs gap
        WordRecord::from_raw(3, "üç".into(), Some(1.10), Some(1.90), Some(0.96)),  // 5 cs gap
        // Orphan words after sentence end (split on 0.7s silence gap).
        WordRecord::from_raw(4, "Dört".into(), Some(3.00), Some(3.30), Some(0.90)),
        WordRecord::from_raw(5, "beş".into(), Some(3.30), Some(3.70), Some(0.90)),
        WordRecord::from_raw(6, "altı".into(), Some(5.00), Some(5.50), Some(0.90)),
    ];

    let out = export_single(&doc, OutputFormat::AssKaraoke, &stem)?;
    let raw = read_text_no_bom(&out[0])?;
    let dialogues: Vec<&str> = raw
        .lines()
        .filter_map(|l| l.strip_prefix("Dialogue: "))
        .collect();
    assert_eq!(dialogues.len(), 3);

    for (idx, d) in dialogues.iter().enumerate() {
        let cols: Vec<&str> = d.splitn(EXPECTED_ASS_EVENT_COLUMNS, ',').collect();
        let line_dur_cs = parse_ass_ts_cs(cols[2])? - parse_ass_ts_cs(cols[1])?;
        let (sum_cs, _) = extract_ass_karaoke_tags(cols[9])?;
        assert!(
            sum_cs <= line_dur_cs,
            "dialogue {idx}: karaoke sum {sum_cs}cs exceeds line duration {line_dur_cs}cs in '{}'",
            cols[9]
        );
    }

    // Sentence 1 has 40 + 15 + 50 + 5 + 80 = 190 cs inside a 200 cs line.
    let s1_cols: Vec<&str> = dialogues[0]
        .splitn(EXPECTED_ASS_EVENT_COLUMNS, ',')
        .collect();
    let (s1_sum, s1_text) = extract_ass_karaoke_tags(s1_cols[9])?;
    assert_eq!(s1_sum, 190);
    assert_eq!(s1_text, "Bir iki üç");
    assert!(s1_cols[9].contains(r"{\k15}"));
    assert!(s1_cols[9].contains(r"{\kf80}üç"));
    Ok(())
}

#[test]
fn ass_neutralizes_override_braces_newlines_and_control_chars() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("aegisub_brace_guard");
    let mut doc = base_doc("Title\r\nBad\u{0007}.mp4", Some(2.0));
    doc.sentences = vec![SentenceRecord {
        id: 1,
        text: "{\\pos(0,0)}Merhaba\r\n{\\an8}dünya\u{0001}".to_string(),
        start: Some(0.0),
        end: Some(2.0),
        speaker: Some("{\\b1}Ali\u{0008}".to_string()),
    }];
    doc.words = vec![
        WordRecord::from_raw(1, "{\\fs99}Merhaba".into(), Some(0.0), Some(1.0), Some(0.9)),
        WordRecord::from_raw(2, "dünya{\\c&HFF&}".into(), Some(1.0), Some(2.0), Some(0.9)),
    ];

    let out = export_single(&doc, OutputFormat::AssKaraoke, &stem)?;
    let raw = read_text_no_bom(&out[0])?;
    assert!(raw.contains("Title Bad\n"));
    assert!(!raw.contains('\u{0007}'));
    assert!(!raw.contains('\u{0001}'));
    assert!(!raw.contains('\u{0008}'));

    let dialogue = raw
        .lines()
        .find_map(|l| l.strip_prefix("Dialogue: "))
        .ok_or("missing Dialogue line")?;
    let cols: Vec<&str> = dialogue.splitn(EXPECTED_ASS_EVENT_COLUMNS, ',').collect();
    assert_eq!(cols[4], r"(\b1)Ali");
    let (_, plain) = extract_ass_karaoke_tags(cols[9])?;
    assert!(!plain.contains('{') && !plain.contains('}'));
    assert!(plain.contains(r"(\fs99)Merhaba"));
    assert!(plain.contains(r"dünya(\c&HFF&)"));
    Ok(())
}

#[test]
fn ass_neutralizes_backslash_line_break_and_hard_space_sequences() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("aegisub_backslash");
    let mut doc = base_doc("bs.mp4", Some(2.0));
    doc.sentences = vec![SentenceRecord {
        id: 1,
        text: r"ilk\Nikinci\nüçüncü\hdördüncü".to_string(),
        start: Some(0.0),
        end: Some(2.0),
        speaker: None,
    }];

    let out = export_single(&doc, OutputFormat::AssKaraoke, &stem)?;
    let raw = read_text_no_bom(&out[0])?;
    let dialogue = raw
        .lines()
        .find_map(|l| l.strip_prefix("Dialogue: "))
        .ok_or("missing Dialogue line")?;
    let cols: Vec<&str> = dialogue.splitn(EXPECTED_ASS_EVENT_COLUMNS, ',').collect();
    let (_, plain) = extract_ass_karaoke_tags(cols[9])?;
    assert!(!plain.contains(r"\N"));
    assert!(!plain.contains(r"\n"));
    assert!(!plain.contains(r"\h"));
    Ok(())
}

#[test]
fn ass_karaoke_kf_sum_never_exceeds_line_duration_for_overlapping_or_sub_cs_words() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("aegisub_overlap_sum");
    let mut doc = base_doc("overlap.mp4", Some(1.0));
    doc.sentences = vec![SentenceRecord {
        id: 1,
        text: "bir iki üç".to_string(),
        start: Some(0.0),
        end: Some(1.0),
        speaker: None,
    }];
    doc.words = vec![
        WordRecord::from_raw(1, "bir".into(), Some(0.0), Some(0.8), Some(0.9)),
        WordRecord::from_raw(2, "iki".into(), Some(0.5), Some(1.0), Some(0.9)),
    ];

    let out = export_single(&doc, OutputFormat::AssKaraoke, &stem)?;
    let raw = read_text_no_bom(&out[0])?;
    let dialogue = raw
        .lines()
        .find_map(|l| l.strip_prefix("Dialogue: "))
        .ok_or("missing Dialogue line")?;
    let cols: Vec<&str> = dialogue.splitn(EXPECTED_ASS_EVENT_COLUMNS, ',').collect();
    let line_dur_cs = parse_ass_ts_cs(cols[2])? - parse_ass_ts_cs(cols[1])?;
    let (sum_cs, _) = extract_ass_karaoke_tags(cols[9])?;
    assert!(
        sum_cs <= line_dur_cs,
        "sum {sum_cs}cs > line {line_dur_cs}cs"
    );
    Ok(())
}

#[test]
fn ass_karaoke_preserves_word_order_and_zero_overlaps_on_backward_word_jump() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("aegisub_backward_jump");
    let mut doc = base_doc("film.mp4", Some(552.0));
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "Bu da ne yapacaksın?".to_string(),
            start: Some(547.129),
            end: Some(548.170),
            speaker: None,
        },
        SentenceRecord {
            id: 2,
            text: "Çek çabuk! Bu para mı?".to_string(),
            start: Some(548.360),
            end: Some(548.436),
            speaker: None,
        },
        SentenceRecord {
            id: 3,
            text: "Çek çabuk!".to_string(),
            start: Some(548.520),
            end: Some(548.997),
            speaker: None,
        },
    ];
    doc.words = vec![
        WordRecord::from_raw(1, "Bu".into(), Some(547.129), Some(547.169), Some(0.1)),
        WordRecord::from_raw(2, "da".into(), Some(547.189), Some(547.229), Some(0.1)),
        WordRecord::from_raw(3, "ne".into(), Some(547.229), Some(547.870), Some(0.2)),
        WordRecord::from_raw(
            4,
            "yapacaksın?".into(),
            Some(547.910),
            Some(548.170),
            Some(0.1),
        ),
        WordRecord::from_raw(5, "Çek".into(), Some(548.360), Some(548.643), Some(0.0)),
        WordRecord::from_raw(
            6,
            "çabuk!".into(),
            Some(548.664),
            Some(549.534),
            Some(0.001),
        ),
        // Backward timestamp jump inside sentence 2:
        WordRecord::from_raw(7, "Bu".into(), Some(548.060), Some(548.220), Some(0.087)),
        WordRecord::from_raw(8, "para".into(), Some(548.260), Some(548.380), Some(0.579)),
        WordRecord::from_raw(9, "mı?".into(), Some(548.400), Some(548.440), Some(0.396)),
        WordRecord::from_raw(10, "Çek".into(), Some(548.520), Some(548.640), Some(0.904)),
        WordRecord::from_raw(
            11,
            "çabuk!".into(),
            Some(548.680),
            Some(548.921),
            Some(0.422),
        ),
    ];

    let out = export_single(&doc, OutputFormat::AssKaraoke, &stem)?;
    let raw = read_text_no_bom(&out[0])?;
    let dialogues: Vec<Vec<&str>> = raw
        .lines()
        .filter_map(|l| l.strip_prefix("Dialogue: "))
        .map(|l| l.splitn(EXPECTED_ASS_EVENT_COLUMNS, ',').collect())
        .collect();
    assert_eq!(dialogues.len(), 3);

    let mut prev_end_cs = 0u64;
    let mut texts = Vec::new();
    for cols in &dialogues {
        let st_cs = parse_ass_ts_cs(cols[1])?;
        let en_cs = parse_ass_ts_cs(cols[2])?;
        assert!(
            st_cs >= prev_end_cs,
            "ASS dialogue overlap: {st_cs} < {prev_end_cs}"
        );
        let (sum_cs, plain) = extract_ass_karaoke_tags(cols[9])?;
        assert!(
            sum_cs <= en_cs - st_cs,
            "kf sum {sum_cs} > line {}",
            en_cs - st_cs
        );
        texts.push(plain);
        prev_end_cs = en_cs;
    }
    assert_eq!(
        texts,
        vec![
            "Bu da ne yapacaksın?",
            "Çek çabuk! Bu para mı?",
            "Çek çabuk!"
        ]
    );
    Ok(())
}

// ============================================================================
// Group D: Spotify / Music `.lrc`
// ============================================================================

#[test]
fn lrc_timestamps_monotonic_valid_format_and_no_blank_or_control_leak() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("spotify_lrc");
    let mut doc = base_doc("Parça Adı.mp3", Some(12.0));
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "İlk dize\r\naynı satırda\u{0007}".to_string(),
            start: Some(0.0),
            end: Some(2.4),
            speaker: None,
        },
        SentenceRecord {
            id: 2,
            text: "   \n\t\u{0001}  ".to_string(), // empty after sanitize -> skipped
            start: Some(2.5),
            end: Some(3.0),
            speaker: None,
        },
        SentenceRecord {
            id: 3,
            text: "İkinci dize İıŞĞÇÖÜ".to_string(),
            start: Some(4.12),
            end: Some(7.0),
            speaker: None,
        },
        SentenceRecord {
            id: 4,
            text: "Üçüncü dize".to_string(),
            start: Some(4.12), // equal monotonic allowed
            end: Some(9.5),
            speaker: None,
        },
    ];

    let out = export_single(&doc, OutputFormat::Lrc, &stem)?;
    let raw = read_text_no_bom(&out[0])?;
    let lines: Vec<&str> = raw.lines().collect();
    assert_eq!(lines[0], "[ti:Parça Adı]");
    assert_eq!(lines[1], "[la:tr]");
    assert_eq!(lines[2], "[by:WHIXPI]");

    let mut prev_cs: Option<u64> = None;
    let mut lyric_count = 0usize;
    for line in &lines[3..] {
        assert!(!line.is_empty(), "LRC must not emit blank lyric lines");
        assert!(
            !line.chars().any(char::is_control),
            "control char leaked into LRC line: {line:?}"
        );
        let rest = line.strip_prefix('[').ok_or("lyric line missing '['")?;
        let (ts, text) = rest
            .split_once("] ")
            .ok_or("lyric line missing '] ' separator")?;
        let cs = parse_lrc_ts_cs(ts)?;
        assert!(!text.is_empty());
        if let Some(prev) = prev_cs {
            assert!(
                cs >= prev,
                "LRC timestamps must be monotonic: {cs} < {prev}"
            );
        }
        prev_cs = Some(cs);
        lyric_count += 1;
    }
    assert_eq!(lyric_count, 3);
    assert_eq!(lines[3], "[00:00.00] İlk dize aynı satırda");
    Ok(())
}

#[test]
fn lrc_over_60_minutes_overflows_minutes_without_wrapping_hours() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("lrc_overflow");
    let mut doc = base_doc("konser_kaydi.flac", Some(10_805.0));
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "Tam altmışıncı dakika.".to_string(),
            start: Some(3600.0),
            end: Some(3602.0),
            speaker: None,
        },
        SentenceRecord {
            id: 2,
            text: "Altmış beşinci dakika on iki virgül otuz dört.".to_string(),
            start: Some(65.0 * 60.0 + 12.34),
            end: Some(65.0 * 60.0 + 15.0),
            speaker: None,
        },
        SentenceRecord {
            id: 3,
            text: "Üçüncü saat başı.".to_string(),
            start: Some(10_800.0),
            end: Some(10_803.0),
            speaker: None,
        },
    ];

    let out = export_single(&doc, OutputFormat::Lrc, &stem)?;
    let raw = read_text_no_bom(&out[0])?;
    assert!(raw.contains("[60:00.00] Tam altmışıncı dakika.\n"));
    assert!(raw.contains("[65:12.34] Altmış beşinci dakika on iki virgül otuz dört.\n"));
    assert!(raw.contains("[180:00.00] Üçüncü saat başı.\n"));
    Ok(())
}

#[test]
fn lrc_word_only_fallback_groups_on_silence_and_8_word_cap() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("lrc_words_only");
    let mut doc = base_doc("solo.wav", Some(8.0));
    for i in 0..10u32 {
        let s = f64::from(i) * 0.25;
        doc.words.push(WordRecord::from_raw(
            i + 1,
            format!("k{}", i + 1),
            Some(s),
            Some(s + 0.2),
            Some(0.95),
        ));
    }
    doc.words.push(WordRecord::from_raw(
        11,
        "son".into(),
        Some(4.0), // > 0.7s silence gap after previous word
        Some(4.5),
        Some(0.95),
    ));

    let out = export_single(&doc, OutputFormat::Lrc, &stem)?;
    let raw = read_text_no_bom(&out[0])?;
    let lyrics: Vec<&str> = raw.lines().skip(3).collect();
    assert_eq!(lyrics.len(), 3);
    assert_eq!(lyrics[0], "[00:00.00] k1 k2 k3 k4 k5 k6 k7 k8");
    assert_eq!(lyrics[1], "[00:02.00] k9 k10");
    assert_eq!(lyrics[2], "[00:04.00] son");
    Ok(())
}

#[test]
fn lrc_sorts_out_of_order_sentences_monotonically() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("lrc_unsorted");
    let mut doc = base_doc("unsorted.mp3", Some(5.0));
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "Sonraki".to_string(),
            start: Some(3.0),
            end: Some(4.0),
            speaker: None,
        },
        SentenceRecord {
            id: 2,
            text: "Önceki".to_string(),
            start: Some(1.0),
            end: Some(2.0),
            speaker: None,
        },
    ];

    let out = export_single(&doc, OutputFormat::Lrc, &stem)?;
    let raw = read_text_no_bom(&out[0])?;
    let lyrics: Vec<&str> = raw.lines().skip(3).collect();
    assert!(lyrics[0].starts_with("[00:01.00]"));
    assert!(lyrics[1].starts_with("[00:03.00]"));
    Ok(())
}

// ============================================================================
// Group E: DMM Package & External Consumer Scripts
// ============================================================================

#[test]
fn dmm_package_3_files_schema_1_0_and_legacy_veri_json_parity() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("dmm_schema_check");
    let mut doc = base_doc("kayit.wav", Some(4.5));
    doc.warnings.push(WarningRecord {
        code: "vad_fallback".to_string(),
        message: "Energy VAD fallback".to_string(),
        stage: Some("vad".to_string()),
    });
    doc.sentences = vec![SentenceRecord {
        id: 1,
        text: "İlk cümle.".to_string(),
        start: Some(0.0),
        end: Some(2.0),
        speaker: Some("A".to_string()),
    }];
    doc.words = vec![
        WordRecord::from_raw(1, "İlk".into(), Some(-0.0), Some(0.5), Some(0.91)),
        WordRecord::from_raw(2, "cümle.".into(), Some(0.6), Some(2.0), Some(0.89)),
        WordRecord::from_raw(3, "eksik".into(), None, Some(2.5), None),
        WordRecord::from_raw(
            4,
            "bozuk".into(),
            Some(f64::NAN),
            Some(3.0),
            Some(f64::INFINITY),
        ),
    ];

    let paths = write_dmm_package(&doc, &stem)?;
    // DMM_TIMING_CONTRACT.md v1.0 defines exactly 3 files (no _veri_sentences.csv).
    assert_eq!(paths.len(), 3);
    assert!(paths[0].to_string_lossy().ends_with("_veri.json"));
    assert!(paths[1].to_string_lossy().ends_with("_veri_timing.json"));
    assert!(paths[2].to_string_lossy().ends_with("_veri_words.csv"));

    let veri_raw = read_text_no_bom(&paths[0])?;
    let timing_raw = read_text_no_bom(&paths[1])?;
    for raw in [&veri_raw, &timing_raw] {
        assert!(!raw.contains("NaN"));
        assert!(!raw.contains("Infinity"));
        assert!(!raw.contains("-0.0"));
    }

    let veri: Value = serde_json::from_str(&veri_raw)?;
    let timing: Value = serde_json::from_str(&timing_raw)?;
    assert_eq!(timing["schema_version"], "1.0");
    assert_eq!(veri["schema_version"], "1.0");
    assert_eq!(veri["file_name"], timing["source"]["file_name"]);
    assert_eq!(veri["language"], timing["source"]["language"]);
    assert_eq!(
        veri["duration_seconds"],
        timing["source"]["duration_seconds"]
    );
    assert_eq!(veri["segments"], timing["sentences"]);
    assert_eq!(veri["words"], timing["words"]);
    assert_eq!(veri["validation"], timing["validation"]);
    assert_eq!(veri["warnings"], timing["warnings"]);
    assert_eq!(veri["processing"], timing["processing"]);
    assert!(veri.get("stages").is_none());

    // BTreeMap ensures deterministic alphabetical stage key ordering.
    let stage_keys: Vec<&str> = timing["stages"]
        .as_object()
        .ok_or("stages must be an object")?
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(stage_keys, vec!["asr_align", "decode"]);

    let words_len = timing["words"]
        .as_array()
        .ok_or("words must be array")?
        .len();
    let total = timing["validation"]["total_words"]
        .as_u64()
        .ok_or("total_words")?;
    let timed = timing["validation"]["timed_words"]
        .as_u64()
        .ok_or("timed_words")?;
    let untimed = timing["validation"]["untimed_words"]
        .as_u64()
        .ok_or("untimed_words")?;
    let invalid = timing["validation"]["invalid_timing_words"]
        .as_u64()
        .ok_or("invalid_timing_words")?;
    assert_eq!(total, words_len as u64);
    assert_eq!(timed + untimed, total);
    assert!(invalid <= untimed);
    assert_eq!(timing["validation"]["warning_count"], 1);
    assert_eq!(timing["status"], "success_with_warnings");
    Ok(())
}

#[test]
fn dmm_words_csv_rfc4180_headers_escaping_turkish_and_json_parity() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("csv_rfc4180");
    let mut doc = base_doc("turkce.wav", Some(5.0));
    doc.words = vec![
        WordRecord::from_raw(
            1,
            "İstanbul, \"Şehir\"".into(),
            Some(0.0),
            Some(0.8),
            Some(0.95),
        ),
        WordRecord::from_raw(2, "satır\nİıŞĞÇÖÜ".into(), Some(0.9), Some(1.6), Some(0.91)),
        WordRecord::from_raw(3, "eksik".into(), None, Some(2.0), None),
        WordRecord::from_raw(4, "gecersiz".into(), Some(3.0), Some(2.0), Some(0.4)),
    ];

    let paths = write_dmm_package(&doc, &stem)?;
    let csv_raw = read_text_no_bom(&paths[2])?;
    let timing: Value = serde_json::from_str(&read_text_no_bom(&paths[1])?)?;
    let jwords = timing["words"].as_array().ok_or("words must be array")?;

    // Raw CSV must quote fields containing commas, double quotes, and newlines per RFC 4180.
    assert!(csv_raw.contains("\"İstanbul, \"\"Şehir\"\"\""));
    assert!(csv_raw.contains("\"satır\nİıŞĞÇÖÜ\""));

    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(true)
        .from_reader(csv_raw.as_bytes());
    assert_eq!(
        rdr.headers()?.iter().collect::<Vec<_>>(),
        EXPECTED_CSV_HEADERS
    );
    let rows: Vec<csv::StringRecord> = rdr.records().collect::<std::result::Result<_, _>>()?;
    assert_eq!(rows.len(), jwords.len());
    for (i, (row, jw)) in rows.iter().zip(jwords.iter()).enumerate() {
        assert_eq!(row.get(0), Some((i + 1).to_string().as_str()));
        assert_eq!(row.get(1), jw["word"].as_str());
        assert_eq!(row.get(5), jw["timing_status"].as_str());
        for (col, key) in [(2, "start"), (3, "end"), (4, "alignment_score")] {
            let cell = row.get(col).ok_or("missing csv col")?;
            assert!(
                !cell.contains(','),
                "decimal separator must be dot, not comma"
            );
            if jw[key].is_null() {
                assert_eq!(cell, "");
            } else {
                let cf: f64 = cell.parse()?;
                let jf = jw[key].as_f64().ok_or("json float expected")?;
                assert!((cf - jf).abs() == 0.0);
            }
        }
    }
    Ok(())
}

#[test]
fn dmm_external_consumer_timing_and_text_invariants() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("dmm_consumers");
    let mut doc = base_doc("sample_tr_clip.wav", Some(6.0));
    doc.words = vec![
        WordRecord::from_raw(1, "Claude,".into(), Some(0.12), Some(0.45), Some(0.92)),
        WordRecord::from_raw(2, "İstanbul'da".into(), Some(0.50), Some(1.10), Some(0.94)),
        WordRecord::from_raw(3, "çalışıyor.".into(), Some(1.15), Some(1.75), Some(0.95)),
        WordRecord::from_raw(4, "Peki".into(), Some(2.05), Some(2.35), Some(0.88)),
        WordRecord::from_raw(5, "zamansız".into(), None, Some(2.50), None),
        WordRecord::from_raw(6, "nasıl?".into(), Some(2.60), Some(3.00), Some(0.93)),
    ];

    let paths = write_dmm_package(&doc, &stem)?;
    let csv_bytes = fs::read(&paths[2])?;
    // Critical for `metin_cikar.py`, which opens CSV with `encoding="utf-8"` (NOT utf-8-sig).
    assert!(!csv_bytes.starts_with(&UTF8_BOM));
    let csv_text = String::from_utf8(csv_bytes)?;

    let mut rdr = csv::Reader::from_reader(csv_text.as_bytes());
    let headers: Vec<String> = rdr.headers()?.iter().map(ToOwned::to_owned).collect();
    let idx_word = headers
        .iter()
        .position(|h| h == "word")
        .ok_or("missing word col")?;
    let idx_start = headers
        .iter()
        .position(|h| h == "start")
        .ok_or("missing start col")?;
    let idx_end = headers
        .iter()
        .position(|h| h == "end")
        .ok_or("missing end col")?;

    let mut sentences_built = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut prev_start: Option<f64> = None;

    for row in rdr.records() {
        let rec = row?;
        let word = rec.get(idx_word).ok_or("missing word cell")?;
        let start_s = rec.get(idx_start).ok_or("missing start cell")?;
        let end_s = rec.get(idx_end).ok_or("missing end cell")?;
        // `metin_cikar.py` skips rows where start is empty and indexes `word[-1]`.
        if start_s.is_empty() {
            continue;
        }
        assert!(
            !word.is_empty(),
            "empty word would crash metin_cikar.py word[-1]"
        );
        let start: f64 = start_s.parse()?;
        let end: f64 = end_s.parse()?;
        assert!(start.is_finite() && end.is_finite() && start <= end);
        if let Some(ps) = prev_start {
            assert!(
                start >= ps,
                "kelime_zamanlari.py expects chronological word order"
            );
        }
        prev_start = Some(start);
        current.push(word.to_string());
        if word.ends_with(['.', '?', '!']) {
            sentences_built.push(current.join(" "));
            current.clear();
        }
    }
    assert_eq!(
        sentences_built,
        vec!["Claude, İstanbul'da çalışıyor.", "Peki nasıl?"]
    );
    Ok(())
}

#[test]
fn dmm_output_stem_with_dots_and_invalid_stems_rejected() -> TestResult {
    let dir = tempdir()?;
    let doc = base_doc("video.v3.mp4", Some(2.0));
    let dotted = dir.path().join("my.video.2026.final");
    let written = export_all(&doc, &ALL_FORMATS, &dotted)?;
    assert_eq!(written.len(), EXPECTED_EXPORT_FILES);
    for p in &written {
        assert!(
            p.to_string_lossy().contains("my.video.2026.final"),
            "dotted stem stripped in {}",
            p.display()
        );
    }

    // Deduplication preserves first-seen ordering.
    let dedup = export_all(
        &doc,
        &[
            OutputFormat::Vtt,
            OutputFormat::DmmPackage,
            OutputFormat::Vtt,
            OutputFormat::DmmPackage,
        ],
        &dir.path().join("dedup_case"),
    )?;
    assert_eq!(dedup.len(), 4);
    assert!(dedup[0].to_string_lossy().ends_with(".vtt"));
    assert!(dedup[1].to_string_lossy().ends_with("_veri.json"));

    assert!(export_single(&doc, OutputFormat::DmmPackage, Path::new("")).is_err());
    assert!(export_single(&doc, OutputFormat::DmmPackage, Path::new("dir/")).is_err());
    assert!(export_single(&doc, OutputFormat::DmmPackage, Path::new(r"dir\")).is_err());
    Ok(())
}

// ============================================================================
// Group F: DOCX & ODT Archives
// ============================================================================

#[test]
fn docx_ooxml_archive_structure_xml_escape_and_turkish_roundtrip() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("word_docx");
    let mut doc = base_doc("A & B <Test>.mp4", Some(3.0));
    doc.sentences = vec![SentenceRecord {
        id: 1,
        text: "İıŞĞÇÖÜ <x attr=\"1\"> & 'y'\u{0000}\u{0008}\u{000B}\u{000C}\u{001F}\u{FFFE}\u{FFFF}\tok".to_string(),
        start: Some(0.0),
        end: Some(3.0),
        speaker: Some("K&L<M>".to_string()),
    }];

    let out = export_single(&doc, OutputFormat::Docx, &stem)?;
    assert_zip_entries_dos_epoch(&out[0])?;

    let mut zip = ZipArchive::new(fs::File::open(&out[0])?)?;
    let names: Vec<String> = (0..zip.len())
        .map(|i| zip.by_index(i).and_then(|e| Ok(e.name()?.into_owned())))
        .collect::<std::result::Result<_, _>>()?;
    assert_eq!(
        names,
        vec!["[Content_Types].xml", "_rels/.rels", "word/document.xml"]
    );

    let mut doc_xml = String::new();
    for name in &names {
        let mut entry = zip.by_name(name)?;
        assert_eq!(entry.compression(), CompressionMethod::Deflated);
        let mut xml = String::new();
        entry.read_to_string(&mut xml)?;
        let decoded = parse_xml_strict_and_extract_text(&xml)?;
        if name == "word/document.xml" {
            assert!(!xml.contains("<x attr=\"1\">"));
            assert!(xml.contains("&lt;x attr=&quot;1&quot;&gt; &amp; &apos;y&apos;"));
            assert!(xml.contains("K&amp;L&lt;M&gt;"));
            doc_xml = decoded;
        }
    }
    for ch in TURKISH_CHARS {
        assert!(doc_xml.contains(ch), "DOCX missing Turkish char {ch}");
    }
    assert!(doc_xml.contains("\tok"));
    for illegal in [
        '\u{0000}', '\u{0008}', '\u{000B}', '\u{000C}', '\u{001F}', '\u{FFFE}', '\u{FFFF}',
    ] {
        assert!(!doc_xml.contains(illegal));
    }
    Ok(())
}

#[test]
fn odt_odf_archive_mimetype_first_stored_xml_escape_and_turkish() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("libre_odt");
    let mut doc = base_doc("Örnek & <ODT>.mp4", Some(2.5));
    doc.sentences = vec![SentenceRecord {
        id: 1,
        text: "İıŞĞÇÖÜ <tag> & \"q\" 's'\u{0007}\u{FFFF}".to_string(),
        start: Some(0.5),
        end: Some(2.5),
        speaker: Some("Konuşmacı<1>&2".to_string()),
    }];

    let out = export_single(&doc, OutputFormat::Odt, &stem)?;
    assert_zip_entries_dos_epoch(&out[0])?;

    let mut zip = ZipArchive::new(fs::File::open(&out[0])?)?;
    assert_eq!(zip.len(), 4);
    {
        let mut first = zip.by_index(0)?;
        assert_eq!(first.name()?.as_ref(), "mimetype");
        assert_eq!(first.compression(), CompressionMethod::Stored);
        assert_eq!(first.compressed_size(), first.size());
        let mut bytes = Vec::new();
        first.read_to_end(&mut bytes)?;
        assert_eq!(bytes, b"application/vnd.oasis.opendocument.text");
    }

    let mut manifest = String::new();
    zip.by_name("META-INF/manifest.xml")?
        .read_to_string(&mut manifest)?;
    let _ = parse_xml_strict_and_extract_text(&manifest)?;
    assert!(manifest.contains("manifest:full-path=\"/\""));
    assert!(manifest.contains("manifest:full-path=\"styles.xml\""));
    assert!(manifest.contains("manifest:full-path=\"content.xml\""));

    let mut styles_xml = String::new();
    zip.by_name("styles.xml")?.read_to_string(&mut styles_xml)?;
    let _ = parse_xml_strict_and_extract_text(&styles_xml)?;
    assert!(styles_xml.contains(r#"style:use-window-font-color="true""#));

    let mut content_xml = String::new();
    zip.by_name("content.xml")?
        .read_to_string(&mut content_xml)?;
    assert!(!content_xml.contains("<tag>"));
    assert!(content_xml.contains("&lt;tag&gt; &amp; &quot;q&quot; &apos;s&apos;"));
    let decoded = parse_xml_strict_and_extract_text(&content_xml)?;
    for ch in TURKISH_CHARS {
        assert!(decoded.contains(ch), "ODT missing Turkish char {ch}");
    }
    assert!(!decoded.contains('\u{0007}') && !decoded.contains('\u{FFFF}'));
    Ok(())
}

#[test]
fn office_docs_word_only_fallback_and_path_masked_title() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("office_fallback");
    let mut doc = base_doc(r"C:\Users\SecretName\gizli_klasor\rapor.mp4", Some(2.0));
    doc.words = vec![
        WordRecord::from_raw(1, "Kelime".into(), Some(0.0), Some(0.5), Some(0.9)),
        WordRecord::from_raw(2, "yedek".into(), Some(0.6), Some(1.0), Some(0.9)),
    ];

    let docx_out = export_single(&doc, OutputFormat::Docx, &stem)?;
    let odt_out = export_single(&doc, OutputFormat::Odt, &stem)?;

    let mut docx_xml = String::new();
    ZipArchive::new(fs::File::open(&docx_out[0])?)?
        .by_name("word/document.xml")?
        .read_to_string(&mut docx_xml)?;
    assert!(docx_xml.contains(">rapor</w:t>"));
    assert!(docx_xml.contains(">Kelime yedek</w:t>"));

    let mut odt_xml = String::new();
    ZipArchive::new(fs::File::open(&odt_out[0])?)?
        .by_name("content.xml")?
        .read_to_string(&mut odt_xml)?;
    assert!(odt_xml.contains("text:outline-level=\"1\">rapor</text:h>"));
    assert!(odt_xml.contains(">Kelime yedek</text:p>"));
    Ok(())
}

// ============================================================================
// Group G: Markdown (Obsidian) / Timed TXT / Plain TXT & Determinism
// ============================================================================

#[test]
fn markdown_obsidian_yaml_frontmatter_escaping_and_paragraph_splits() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("obsidian_note");
    let mut nan_doc = base_doc("bad_dur.mp4", Some(f64::NAN));
    nan_doc.sentences.clear();
    assert!(
        export_single(
            &nan_doc,
            OutputFormat::Markdown,
            &dir.path().join("nan_dur")
        )
        .is_err(),
        "non-finite source.duration_seconds must be rejected by DMM contract"
    );

    let mut doc = base_doc(r#"C:\Users\Secret\Not: "Başlık" İıŞĞÇÖÜ.mp4"#, None);
    doc.processing.model_name = "Model: \"v1\" \\ Türkçe".to_string();
    let long_seg = "Uzun ".repeat(90); // 450 bytes > 420 char threshold
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "Bir.".to_string(),
            start: Some(0.0),
            end: Some(0.5),
            speaker: Some("A".to_string()),
        },
        SentenceRecord {
            id: 2,
            text: "İki.".to_string(),
            start: Some(0.7),
            end: Some(1.0),
            speaker: Some("B".to_string()), // speaker change
        },
        SentenceRecord {
            id: 3,
            text: "Üç.".to_string(),
            start: Some(3.0), // >= 1.5s gap
            end: Some(3.4),
            speaker: Some("B".to_string()),
        },
        SentenceRecord {
            id: 4,
            text: "Dört.".to_string(),
            start: Some(3.5),
            end: Some(3.9),
            speaker: Some("B".to_string()),
        },
        SentenceRecord {
            id: 5,
            text: "Beş.".to_string(),
            start: Some(4.0),
            end: Some(4.4),
            speaker: Some("B".to_string()),
        },
        SentenceRecord {
            id: 6,
            text: "Altı.".to_string(),
            start: Some(4.5),
            end: Some(4.9),
            speaker: Some("B".to_string()),
        },
        SentenceRecord {
            id: 7,
            text: "Yedi.".to_string(), // 5th sentence in B group -> triggers max 4 split
            start: Some(5.0),
            end: Some(5.4),
            speaker: Some("B".to_string()),
        },
        SentenceRecord {
            id: 8,
            text: long_seg.trim().to_string(), // triggers > 420 char split
            start: Some(5.5),
            end: Some(9.0),
            speaker: Some("B".to_string()),
        },
    ];

    let out = export_single(&doc, OutputFormat::Markdown, &stem)?;
    let raw = read_text_no_bom(&out[0])?;
    let body = raw
        .strip_prefix("---\n")
        .ok_or("Markdown missing opening frontmatter fence")?;
    let (fm, rest) = body
        .split_once("\n---\n\n")
        .ok_or("Markdown missing closing frontmatter fence")?;

    let mut kv = BTreeMap::new();
    for line in fm.lines() {
        let (k, v) = line.split_once(": ").ok_or("bad YAML line")?;
        kv.insert(k, v);
    }
    assert_eq!(kv.len(), 8);
    assert_eq!(kv.get("duration_seconds").copied(), Some("null"));
    assert_eq!(kv.get("schema").copied(), Some("\"1.0\""));
    let source_decoded: String = serde_json::from_str(kv.get("source").ok_or("missing source")?)?;
    assert_eq!(source_decoded, "Not: \"Başlık\" İıŞĞÇÖÜ.mp4");
    assert!(!source_decoded.contains("Secret"));
    let model_decoded: String = serde_json::from_str(kv.get("model").ok_or("missing model")?)?;
    assert_eq!(model_decoded, "Model: \"v1\" \\ Türkçe");

    assert!(rest.starts_with("# "));
    assert!(rest.contains("**[00:00] A:** Bir.\n\n"));
    assert!(rest.contains("**[00:00] B:** İki.\n\n"));
    assert!(rest.contains("**[00:03] B:** Üç. Dört. Beş. Altı.\n\n"));
    assert!(rest.contains("**[00:05] B:** Yedi.\n\n"));
    assert!(rest.contains("**[00:05] B:** Uzun "));
    Ok(())
}

#[test]
fn timed_txt_and_plain_txt_formatting_bom_zero_and_newline_sanitization() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("txt_suite");
    let mut doc = base_doc("txt.wav", Some(5.0));
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "Satır bir\r\nSatır iki\u{0007}".to_string(),
            start: Some(0.0),
            end: Some(1.25),
            speaker: None,
        },
        SentenceRecord {
            id: 2,
            text: "Eksik uçlar".to_string(),
            start: None,
            end: Some(3.5),
            speaker: None,
        },
    ];

    let timed_out = export_single(&doc, OutputFormat::TimedTxt, &stem)?;
    let timed = read_text_no_bom(&timed_out[0])?;
    assert_eq!(
        timed,
        "[00:00:00,000] Satır bir Satır iki [00:00:01,250]\n[--:--:--,---] Eksik uçlar [00:00:03,500]\n"
    );

    let plain_out = export_single(&doc, OutputFormat::PlainTxt, &stem)?;
    let plain = read_text_no_bom(&plain_out[0])?;
    assert_eq!(plain, "Satır bir Satır iki Eksik uçlar\n");

    // Word-only fallback for Plain TXT.
    doc.sentences.clear();
    doc.words = vec![
        WordRecord::from_raw(1, "Bir".into(), Some(0.0), Some(0.5), Some(0.9)),
        WordRecord::from_raw(2, "iki".into(), Some(0.5), Some(1.0), Some(0.9)),
    ];
    let fallback_out = export_single(&doc, OutputFormat::PlainTxt, &dir.path().join("plain_fb"))?;
    assert_eq!(read_text_no_bom(&fallback_out[0])?, "Bir iki\n");
    Ok(())
}

#[test]
fn all_13_files_byte_for_byte_deterministic_reproducibility() -> TestResult {
    let mut doc = base_doc("Determinizm İıŞĞÇÖÜ.mp4", Some(3920.0));
    doc.warnings.push(WarningRecord {
        code: "det_warn".to_string(),
        message: "Consistent warning".to_string(),
        stage: Some("timing".to_string()),
    });
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "Merhaba, \"İstanbul\" & <test> 🚀.".to_string(),
            start: Some(0.0),
            end: Some(2.2),
            speaker: Some("Anlatıcı".to_string()),
        },
        SentenceRecord {
            id: 2,
            text: "Altmış beş dakika sonra devam ediyoruz.".to_string(),
            start: Some(3912.34),
            end: Some(3916.78),
            speaker: None,
        },
    ];
    doc.words = vec![
        WordRecord::from_raw(1, "Merhaba,".into(), Some(0.0), Some(0.5), Some(0.95)),
        WordRecord::from_raw(2, "\"İstanbul\"".into(), Some(0.6), Some(1.3), Some(0.92)),
        WordRecord::from_raw(3, "eksik".into(), None, Some(1.5), None),
        WordRecord::from_raw(4, "gecersiz".into(), Some(f64::NAN), Some(1.9), None),
        WordRecord::from_raw(5, "devam".into(), Some(3914.0), Some(3915.0), Some(0.90)),
    ];

    let dir_a = tempdir()?;
    let dir_b = tempdir()?;
    let paths_a = export_all(&doc, &ALL_FORMATS, &dir_a.path().join("paket.v1"))?;
    // Cross a small wall-clock delta alongside DOS-epoch verification inside DOCX/ODT.
    thread::sleep(Duration::from_millis(50));
    let paths_b = export_all(&doc, &ALL_FORMATS, &dir_b.path().join("paket.v1"))?;

    assert_eq!(paths_a.len(), EXPECTED_EXPORT_FILES);
    assert_eq!(paths_b.len(), EXPECTED_EXPORT_FILES);

    for (pa, pb) in paths_a.iter().zip(paths_b.iter()) {
        assert_eq!(pa.file_name(), pb.file_name());
        let name = pa.to_string_lossy();
        if name.ends_with(".docx") || name.ends_with(".odt") {
            assert_zip_entries_dos_epoch(pa)?;
            assert_zip_entries_dos_epoch(pb)?;
        }
        let bytes_a = fs::read(pa)?;
        let bytes_b = fs::read(pb)?;
        assert_eq!(
            bytes_a,
            bytes_b,
            "non-deterministic bytes for {:?}",
            pa.file_name()
        );
        if !name.ends_with(".docx") && !name.ends_with(".odt") {
            assert!(!bytes_a.starts_with(&UTF8_BOM));
        }
    }
    Ok(())
}

#[test]
fn srt_and_vtt_skip_whitespace_only_cues() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("empty_cue_bug");
    let mut doc = base_doc("ws.mp4", Some(3.0));
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "   \n\t  ".to_string(),
            start: Some(0.0),
            end: Some(1.0),
            speaker: None,
        },
        SentenceRecord {
            id: 2,
            text: "Gerçek cue.".to_string(),
            start: Some(1.2),
            end: Some(2.5),
            speaker: None,
        },
    ];

    let srt_out = export_single(&doc, OutputFormat::SentenceSrt, &stem)?;
    let srt_cues = parse_srt_cues(&read_text_no_bom(&srt_out[0])?)?;
    assert_eq!(srt_cues.len(), 1);
    assert_eq!(srt_cues[0].lines, vec!["Gerçek cue."]);

    let vtt_out = export_single(&doc, OutputFormat::Vtt, &stem)?;
    let vtt_cues = parse_vtt_cues(&read_text_no_bom(&vtt_out[0])?)?;
    assert_eq!(vtt_cues.len(), 1);
    assert_eq!(vtt_cues[0].lines, vec!["Gerçek cue."]);
    Ok(())
}
