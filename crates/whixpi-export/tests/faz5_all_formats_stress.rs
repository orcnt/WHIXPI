use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::Instant;

use quick_xml::events::Event;
use quick_xml::reader::Reader;
use serde_json::Value;
use tempfile::tempdir;
use whixpi_core::{
    DmmDocument, OutputFormat, ProcessingMetadata, SentenceRecord, SourceMetadata, StageRecord,
    TimingStatus, ValidationSummary, WarningRecord, WordRecord,
};
use whixpi_export::{export_all, export_all_with_word_srt, export_single, exporter_for};
use zip::{CompressionMethod, ZipArchive};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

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

const EXPECTED_FILE_COUNT: usize = 13;
const TURKISH_SAMPLE_CHARS: [char; 7] = ['İ', 'ı', 'Ş', 'Ğ', 'Ç', 'Ö', 'Ü'];

fn base_doc(file_name: &str, duration_seconds: Option<f64>) -> DmmDocument {
    let mut stages = BTreeMap::new();
    stages.insert(
        "asr".to_string(),
        StageRecord {
            status: "success".to_string(),
            code: None,
            message: None,
            duration_ms: Some(120),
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
            alignment_engine: "OmniASR-300m".to_string(),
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
        !bytes.starts_with(&[0xEF, 0xBB, 0xBF]),
        "UTF-8 BOM detected in {}",
        path.display()
    );
    let text = String::from_utf8(bytes)?;
    Ok(text)
}

fn parse_xml_and_extract_text(
    xml: &str,
) -> std::result::Result<String, Box<dyn std::error::Error>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().check_end_names = true;
    let mut extracted = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Text(e)) => {
                let raw: &str = e.as_ref();
                extracted.push_str(raw);
            }
            Ok(Event::GeneralRef(e)) => {
                let entity: &str = e.as_ref();
                match entity {
                    "lt" => extracted.push('<'),
                    "gt" => extracted.push('>'),
                    "amp" => extracted.push('&'),
                    "quot" => extracted.push('"'),
                    "apos" => extracted.push('\''),
                    other => {
                        if let Some(ch) = e.resolve_char_ref()? {
                            extracted.push(ch);
                        } else {
                            return Err(format!("unexpected XML entity: &{other};").into());
                        }
                    }
                }
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(err) => {
                return Err(format!("invalid XML at {}: {err}", reader.buffer_position()).into());
            }
        }
    }

    Ok(extracted)
}

fn verify_docx_and_extract_text(
    path: &Path,
) -> std::result::Result<String, Box<dyn std::error::Error>> {
    let file = fs::File::open(path)?;
    let mut zip = ZipArchive::new(file)?;
    let mut doc_text = String::new();

    for name in ["[Content_Types].xml", "_rels/.rels", "word/document.xml"] {
        let mut entry = zip.by_name(name)?;
        let mut xml = String::new();
        entry.read_to_string(&mut xml)?;
        let extracted = parse_xml_and_extract_text(&xml)?;
        if name == "word/document.xml" {
            doc_text = extracted;
        }
    }

    Ok(doc_text)
}

fn verify_odt_and_extract_text(
    path: &Path,
) -> std::result::Result<String, Box<dyn std::error::Error>> {
    let file = fs::File::open(path)?;
    let mut zip = ZipArchive::new(file)?;

    // ODF spec requires `mimetype` as the very first uncompressed entry.
    let mut mime = zip.by_index(0)?;
    assert_eq!(mime.name()?.as_ref(), "mimetype");
    assert_eq!(mime.compression(), CompressionMethod::Stored);
    let mut mime_content = String::new();
    mime.read_to_string(&mut mime_content)?;
    assert_eq!(mime_content, "application/vnd.oasis.opendocument.text");
    drop(mime);

    let mut body_text = String::new();
    for name in ["META-INF/manifest.xml", "content.xml"] {
        let mut entry = zip.by_name(name)?;
        let mut xml = String::new();
        entry.read_to_string(&mut xml)?;
        let extracted = parse_xml_and_extract_text(&xml)?;
        if name == "content.xml" {
            body_text = extracted;
        }
    }

    Ok(body_text)
}

fn verify_all_13_paths_and_office_xml(
    paths: &[std::path::PathBuf],
) -> std::result::Result<(String, String), Box<dyn std::error::Error>> {
    assert_eq!(paths.len(), EXPECTED_FILE_COUNT);

    let mut docx_text = String::new();
    let mut odt_text = String::new();

    for path in paths {
        assert!(path.exists(), "missing output file: {}", path.display());
        let name = path.to_string_lossy();
        if name.ends_with(".docx") {
            docx_text = verify_docx_and_extract_text(path)?;
        } else if name.ends_with(".odt") {
            odt_text = verify_odt_and_extract_text(path)?;
        } else {
            let text = read_text_no_bom(path)?;
            if name.ends_with(".json") {
                let parsed: Value = serde_json::from_str(&text)?;
                assert_eq!(parsed["schema_version"], "1.0");
            } else if name.ends_with(".csv") {
                let mut rdr = csv::ReaderBuilder::new()
                    .has_headers(true)
                    .from_reader(text.as_bytes());
                assert_eq!(
                    rdr.headers()?.iter().collect::<Vec<_>>(),
                    vec![
                        "id",
                        "word",
                        "start",
                        "end",
                        "alignment_score",
                        "timing_status"
                    ]
                );
            }
        }
    }

    Ok((docx_text, odt_text))
}

#[test]
fn all_11_formats_13_files_utf8_no_bom_and_office_xml_valid() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("turkce_tam_paket.v5");

    let mut doc = base_doc("İstanbul Çağrısı Şehir Öyküsü Üzerine.mp4", Some(6.4));
    doc.warnings.push(WarningRecord {
        code: "test_notice".to_string(),
        message: "Bilgilendirme kaydı".to_string(),
        stage: Some("qa".to_string()),
    });
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "İstanbul, ışık, Şehir, Ğazap, Çağrı, Örnek, Ülke.".to_string(),
            start: Some(0.0),
            end: Some(3.1),
            speaker: Some("Konuşmacı Ş".to_string()),
        },
        SentenceRecord {
            id: 2,
            text: "3. bölümde Dr. Işıl ve Prof. Ömer konuştu.".to_string(),
            start: Some(3.4),
            end: Some(6.4),
            speaker: None,
        },
    ];
    doc.words = vec![
        WordRecord::from_raw(1, "İstanbul,".into(), Some(0.0), Some(0.6), Some(0.95)),
        WordRecord::from_raw(2, "ışık,".into(), Some(0.65), Some(1.1), Some(0.92)),
        WordRecord::from_raw(3, "Şehir,".into(), Some(1.15), Some(1.6), Some(0.90)),
        WordRecord::from_raw(4, "Ğazap,".into(), Some(1.65), Some(2.1), Some(0.89)),
        WordRecord::from_raw(5, "Çağrı,".into(), Some(2.15), Some(2.5), Some(0.91)),
        WordRecord::from_raw(6, "Örnek,".into(), Some(2.55), Some(2.85), Some(0.93)),
        WordRecord::from_raw(7, "Ülke.".into(), Some(2.86), Some(3.1), Some(0.94)),
        WordRecord::from_raw(8, "3.".into(), Some(3.4), Some(3.6), Some(0.88)),
        WordRecord::from_raw(9, "bölümde".into(), Some(3.65), Some(4.1), Some(0.91)),
        WordRecord::from_raw(10, "eksik".into(), None, Some(4.4), None),
        WordRecord::from_raw(11, "gecersiz".into(), Some(f64::NAN), Some(4.8), None),
    ];

    let paths = export_all(&doc, &ALL_FORMATS, &stem)?;
    let (docx_text, odt_text) = verify_all_13_paths_and_office_xml(&paths)?;

    for ch in TURKISH_SAMPLE_CHARS {
        assert!(docx_text.contains(ch), "DOCX missing Turkish char {ch}");
        assert!(odt_text.contains(ch), "ODT missing Turkish char {ch}");
    }

    // Cross-check DMM JSON vs CSV row parity (11 rows).
    let timing_json: Value =
        serde_json::from_str(&read_text_no_bom(&stem_path(&stem, "_veri_timing.json"))?)?;
    assert_eq!(timing_json["validation"]["total_words"], 11);
    assert_eq!(timing_json["validation"]["timed_words"], 9);
    assert_eq!(timing_json["validation"]["untimed_words"], 2);
    assert_eq!(timing_json["validation"]["invalid_timing_words"], 1);

    let csv_text = read_text_no_bom(&stem_path(&stem, "_veri_words.csv"))?;
    let mut rdr = csv::Reader::from_reader(csv_text.as_bytes());
    let rows: Vec<csv::StringRecord> = rdr.records().collect::<std::result::Result<_, _>>()?;
    assert_eq!(rows.len(), 11);
    assert_eq!(rows[0].get(1), Some("İstanbul,"));
    assert_eq!(rows[9].get(5), Some("missing_start"));
    assert_eq!(rows[10].get(5), Some("invalid_timing"));

    // Verify `exporter_for` maps every single format cleanly.
    for fmt in ALL_FORMATS {
        let exp = exporter_for(fmt);
        assert_eq!(exp.format(), fmt);
        assert!(!exp.extension().is_empty());
    }

    // Verify `export_all_with_word_srt` keeps DMM untouched while overriding Word SRT.
    let iso_stem = dir.path().join("iso_check");
    let override_words = vec![WordRecord::from_raw(
        1,
        "köprü_kelime".into(),
        Some(0.0),
        Some(0.75),
        Some(0.99),
    )];
    let iso_paths = export_all_with_word_srt(
        &doc,
        Some(&override_words),
        &[OutputFormat::DmmPackage, OutputFormat::WordSrt],
        &iso_stem,
    )?;
    assert_eq!(iso_paths.len(), 4);
    let word_srt = read_text_no_bom(&stem_path(&iso_stem, "_kelime.srt"))?;
    assert!(word_srt.contains("köprü_kelime"));
    assert!(!word_srt.contains("İstanbul,"));
    let iso_csv = read_text_no_bom(&stem_path(&iso_stem, "_veri_words.csv"))?;
    assert!(iso_csv.contains("İstanbul,"));
    assert!(!iso_csv.contains("köprü_kelime"));

    Ok(())
}

#[test]
fn empty_zero_word_document_all_11_formats_clean() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("bos_belge");
    let doc = base_doc("bos.wav", Some(0.0));

    let paths = export_all(&doc, &ALL_FORMATS, &stem)?;
    let (docx_text, odt_text) = verify_all_13_paths_and_office_xml(&paths)?;

    assert!(docx_text.contains("Words: 0"));
    assert!(odt_text.contains("Words: 0"));

    assert_eq!(read_text_no_bom(&stem_path(&stem, "_cumle.srt"))?, "");
    assert_eq!(read_text_no_bom(&stem_path(&stem, "_kelime.srt"))?, "");
    assert_eq!(read_text_no_bom(&stem_path(&stem, "_duz_metin.txt"))?, "");
    assert_eq!(read_text_no_bom(&stem_path(&stem, "_zamanli.txt"))?, "");
    assert_eq!(read_text_no_bom(&stem_path(&stem, ".vtt"))?, "WEBVTT\n\n");

    let ass = read_text_no_bom(&stem_path(&stem, ".ass"))?;
    assert!(ass.contains("[Events]"));
    assert!(!ass.contains("Dialogue:"));

    let lrc = read_text_no_bom(&stem_path(&stem, ".lrc"))?;
    assert!(lrc.contains("[ti:bos]"));

    let md = read_text_no_bom(&stem_path(&stem, ".md"))?;
    assert!(md.contains("word_count: 0"));

    let csv_text = read_text_no_bom(&stem_path(&stem, "_veri_words.csv"))?;
    let mut rdr = csv::Reader::from_reader(csv_text.as_bytes());
    assert_eq!(rdr.records().count(), 0);

    let timing_json: Value =
        serde_json::from_str(&read_text_no_bom(&stem_path(&stem, "_veri_timing.json"))?)?;
    assert_eq!(timing_json["validation"]["total_words"], 0);
    assert_eq!(timing_json["validation"]["timed_words"], 0);
    assert_eq!(timing_json["validation"]["untimed_words"], 0);
    assert_eq!(timing_json["status"], "success");

    Ok(())
}

#[test]
fn emoji_xml_special_chars_and_control_chars_all_11_formats() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("ozel_karakterler");

    let mut doc = base_doc("Test <A&B> \"quoted\" 's' 🚀.mp4", Some(4.5));
    let rich = "İıŞĞÇÖÜ 🚀🔥🎙️🇹🇷 <tag attr=\"1\"> & 'tek' {\u{0001}\u{0008}\u{000B}\u{001F}\u{FFFE}\u{FFFF}\\an8} --> devam";
    doc.sentences = vec![SentenceRecord {
        id: 1,
        text: rich.to_string(),
        start: Some(0.0),
        end: Some(4.5),
        speaker: Some("A<B>&C\"D'".to_string()),
    }];
    doc.words = vec![
        WordRecord::from_raw(1, "🚀🔥".into(), Some(0.0), Some(0.8), Some(0.99)),
        WordRecord::from_raw(2, "<xml>&\"'test'".into(), Some(0.9), Some(1.8), Some(0.95)),
        WordRecord::from_raw(3, "{\\k50}İıŞĞÇÖÜ".into(), Some(1.9), Some(3.0), Some(0.93)),
        WordRecord::from_raw(4, "-->ok".into(), Some(3.1), Some(4.5), Some(0.91)),
    ];

    let paths = export_all(&doc, &ALL_FORMATS, &stem)?;
    let (docx_text, odt_text) = verify_all_13_paths_and_office_xml(&paths)?;

    for (label, text) in [("DOCX", &docx_text), ("ODT", &odt_text)] {
        for needle in ["🚀🔥🎙️🇹🇷", "<tag attr=\"1\">", "& 'tek'", "İıŞĞÇÖÜ"] {
            assert!(
                text.contains(needle),
                "{label} decoded text missing '{needle}': {text}"
            );
        }
        for forbidden in [
            '\u{0001}', '\u{0008}', '\u{000B}', '\u{001F}', '\u{FFFE}', '\u{FFFF}',
        ] {
            assert!(
                !text.contains(forbidden),
                "{label} must strip illegal XML char U+{:04X}",
                forbidden as u32
            );
        }
    }

    // Check raw XML really escapes markup chars.
    let docx_xml = read_zip_entry(&stem_path(&stem, ".docx"), "word/document.xml")?;
    assert!(!docx_xml.contains("<tag attr=\"1\">"));
    assert!(docx_xml.contains("&lt;tag attr=&quot;1&quot;&gt;"));
    assert!(docx_xml.contains("&amp; &apos;tek&apos;"));

    let odt_xml = read_zip_entry(&stem_path(&stem, ".odt"), "content.xml")?;
    assert!(!odt_xml.contains("<tag attr=\"1\">"));
    assert!(odt_xml.contains("&lt;tag attr=&quot;1&quot;&gt;"));
    assert!(odt_xml.contains("&amp; &apos;tek&apos;"));

    // VTT neutralizes `-->` in cue text and `<`/`>` in speaker name.
    let vtt = read_text_no_bom(&stem_path(&stem, ".vtt"))?;
    assert!(vtt.contains("<v AB&amp;C\"D'>"));
    assert!(vtt.contains("-&gt; devam"));
    assert!(!vtt.contains("--> devam"));

    // ASS neutralizes override braces in dialogue payload.
    let ass = read_text_no_bom(&stem_path(&stem, ".ass"))?;
    assert!(ass.contains(r"(\k50)İıŞĞÇÖÜ"));
    assert!(!ass.contains(r"{\k50}İıŞĞÇÖÜ"));

    // Markdown YAML frontmatter remains valid single-line JSON-quoted strings.
    let md = read_text_no_bom(&stem_path(&stem, ".md"))?;
    assert!(md.contains("title: \"Test <A&B> \\\"quoted\\\" 's' 🚀\""));

    // CSV round-trips exact emoji and XML special characters.
    let csv_text = read_text_no_bom(&stem_path(&stem, "_veri_words.csv"))?;
    let mut rdr = csv::Reader::from_reader(csv_text.as_bytes());
    let rows: Vec<csv::StringRecord> = rdr.records().collect::<std::result::Result<_, _>>()?;
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].get(1), Some("🚀🔥"));
    assert_eq!(rows[1].get(1), Some("<xml>&\"'test'"));

    // Verify single-format call path too.
    let single_docx = export_single(&doc, OutputFormat::Docx, &dir.path().join("single"))?;
    assert_eq!(single_docx.len(), 1);
    let _ = verify_docx_and_extract_text(&single_docx[0])?;

    Ok(())
}

#[test]
fn three_hour_25k_word_stress_test_all_11_formats() -> TestResult {
    const TOTAL_SECONDS: f64 = 10_800.0; // 03:00:00,000
    const TOTAL_WORDS: usize = 25_000;
    const WORDS_PER_SENTENCE: usize = 10;
    const TOTAL_SENTENCES: usize = TOTAL_WORDS / WORDS_PER_SENTENCE;

    let vocab = [
        "İstanbul",
        "ışık",
        "şekil",
        "çağrı",
        "ğazap",
        "örnek",
        "ülke",
        "deneme",
        "süresi",
        "bölüm",
    ];

    let mut words = Vec::with_capacity(TOTAL_WORDS);
    let slot = TOTAL_SECONDS / (TOTAL_WORDS as f64); // 0.432 s per word
    for i in 0..TOTAL_WORDS {
        let start = (i as f64) * slot;
        let end = if i + 1 == TOTAL_WORDS {
            TOTAL_SECONDS
        } else {
            start + slot * 0.9
        };
        words.push(WordRecord::from_raw(
            u32::try_from(i + 1)?,
            vocab[i % vocab.len()].to_string(),
            Some(start),
            Some(end),
            Some(0.95),
        ));
    }

    let mut sentences = Vec::with_capacity(TOTAL_SENTENCES);
    for s in 0..TOTAL_SENTENCES {
        let first = s * WORDS_PER_SENTENCE;
        let last = first + WORDS_PER_SENTENCE - 1;
        let text = words[first..=last]
            .iter()
            .map(|w| w.word.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        sentences.push(SentenceRecord {
            id: u32::try_from(s + 1)?,
            text,
            start: words[first].start,
            end: words[last].end,
            speaker: None,
        });
    }

    let mut doc = base_doc("uzun_3saat_yayin.mkv", Some(TOTAL_SECONDS));
    doc.words = words;
    doc.sentences = sentences;

    let dir = tempdir()?;
    let stem = dir.path().join("stress_3h_25k");

    let started = Instant::now();
    let paths = export_all(&doc, &ALL_FORMATS, &stem)?;
    let elapsed = started.elapsed();

    let (docx_text, odt_text) = verify_all_13_paths_and_office_xml(&paths)?;

    // Exact 3-hour timestamp formatting check across every timed format.
    let s_srt = read_text_no_bom(&stem_path(&stem, "_cumle.srt"))?;
    assert!(
        s_srt.contains("--> 03:00:00,000\n"),
        "sentence SRT missing 03:00:00,000"
    );

    let w_srt = read_text_no_bom(&stem_path(&stem, "_kelime.srt"))?;
    assert!(w_srt.contains("25000\n"), "word SRT missing cue 25000");
    assert!(
        w_srt.contains("--> 03:00:00,000\n"),
        "word SRT missing 03:00:00,000"
    );

    let timed_txt = read_text_no_bom(&stem_path(&stem, "_zamanli.txt"))?;
    assert!(
        timed_txt.contains(" [03:00:00,000]\n"),
        "timed TXT missing [03:00:00,000]"
    );

    let vtt = read_text_no_bom(&stem_path(&stem, ".vtt"))?;
    assert!(
        vtt.contains("--> 03:00:00.000\n"),
        "VTT missing 03:00:00.000"
    );

    let ass = read_text_no_bom(&stem_path(&stem, ".ass"))?;
    assert!(
        ass.contains(",3:00:00.00,Default,"),
        "ASS missing 3:00:00.00"
    );

    let lrc = read_text_no_bom(&stem_path(&stem, ".lrc"))?;
    assert!(
        lrc.contains("[179:"),
        "LRC missing minute 179 timestamp near 3 hours"
    );

    let md = read_text_no_bom(&stem_path(&stem, ".md"))?;
    assert!(md.contains("word_count: 25000"));
    assert!(md.contains("duration_seconds: 10800"));
    assert!(
        md.contains("[179:"),
        "Markdown missing [179:xx] near 3 hours"
    );

    assert!(docx_text.contains("Words: 25000"));
    assert!(docx_text.contains("İstanbul ışık şekil"));
    assert!(
        !docx_text.contains("[179:"),
        "DOCX prose document should remain clean and timestamp-free"
    );
    assert!(odt_text.contains("Words: 25000"));
    assert!(odt_text.contains("İstanbul ışık şekil"));
    assert!(
        !odt_text.contains("[179:"),
        "ODT prose document should remain clean and timestamp-free"
    );

    let csv_text = read_text_no_bom(&stem_path(&stem, "_veri_words.csv"))?;
    let mut rdr = csv::Reader::from_reader(csv_text.as_bytes());
    assert_eq!(rdr.records().count(), TOTAL_WORDS);

    // Ensure performance stays well bounded even in debug builds.
    assert!(
        elapsed.as_secs() < 60,
        "3h/25k export took too long: {elapsed:?}"
    );

    Ok(())
}

#[test]
fn non_finite_and_negative_word_timings_never_leak_into_text_outputs() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("bozuk_zaman");
    let mut doc = base_doc("bozuk.mp4", Some(5.0));
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "Sağlam cümle.".to_string(),
            start: Some(0.0),
            end: Some(1.2),
            speaker: None,
        },
        SentenceRecord {
            id: 2,
            text: "Ters cümle.".to_string(),
            start: Some(3.0),
            end: Some(2.0),
            speaker: None,
        },
        SentenceRecord {
            id: 3,
            text: "NaN cümle.".to_string(),
            start: Some(f64::NAN),
            end: Some(4.0),
            speaker: None,
        },
    ];
    doc.words = vec![
        WordRecord::from_raw(1, "Sağlam".into(), Some(0.0), Some(0.5), Some(0.9)),
        WordRecord::from_raw(2, "negatif".into(), Some(-1.0), Some(0.5), Some(0.4)),
        WordRecord::from_raw(3, "ters".into(), Some(2.0), Some(1.0), Some(0.3)),
        WordRecord::from_raw(4, "nan".into(), Some(f64::NAN), Some(1.0), Some(f64::NAN)),
        WordRecord::from_raw(5, "inf".into(), Some(1.0), Some(f64::INFINITY), None),
        WordRecord::from_raw(6, "bos".into(), None, None, None),
    ];

    let paths = export_all(&doc, &ALL_FORMATS, &stem)?;
    let _ = verify_all_13_paths_and_office_xml(&paths)?;

    let json_text = read_text_no_bom(&stem_path(&stem, "_veri_timing.json"))?;
    assert!(!json_text.contains(": NaN"));
    assert!(!json_text.contains(": Infinity"));
    let parsed: Value = serde_json::from_str(&json_text)?;
    assert_eq!(parsed["sentences"][2]["start"], Value::Null);
    assert_eq!(parsed["words"][3]["start"], Value::Null);
    assert_eq!(parsed["words"][3]["alignment_score"], Value::Null);
    assert_eq!(parsed["words"][4]["end"], Value::Null);
    assert_eq!(parsed["validation"]["total_words"], 6);
    assert_eq!(parsed["validation"]["timed_words"], 1);
    assert_eq!(parsed["validation"]["untimed_words"], 5);
    assert_eq!(parsed["validation"]["invalid_timing_words"], 4);

    let s_srt = read_text_no_bom(&stem_path(&stem, "_cumle.srt"))?;
    assert!(s_srt.contains("Sağlam cümle."));
    assert!(!s_srt.contains("Ters cümle."));
    assert!(!s_srt.contains("NaN cümle."));

    let w_srt = read_text_no_bom(&stem_path(&stem, "_kelime.srt"))?;
    assert!(w_srt.contains("Sağlam"));
    assert!(!w_srt.contains("negatif"));
    assert!(!w_srt.contains("ters"));
    assert!(!w_srt.contains("nan"));
    assert!(!w_srt.contains("inf"));
    assert!(!w_srt.contains("bos"));

    assert_eq!(TimingStatus::InvalidTiming.as_str(), "invalid_timing");
    Ok(())
}

fn stem_path(stem: &Path, suffix: &str) -> std::path::PathBuf {
    let mut os = stem.as_os_str().to_os_string();
    os.push(suffix);
    std::path::PathBuf::from(os)
}

fn read_zip_entry(
    zip_path: &Path,
    entry_name: &str,
) -> std::result::Result<String, Box<dyn std::error::Error>> {
    let file = fs::File::open(zip_path)?;
    let mut archive = ZipArchive::new(file)?;
    let mut entry = archive.by_name(entry_name)?;
    let mut out = String::new();
    entry.read_to_string(&mut out)?;
    Ok(out)
}
