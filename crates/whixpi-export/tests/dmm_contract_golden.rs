use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::Path;

use quick_xml::events::Event;
use quick_xml::reader::Reader;
use serde_json::Value;
use tempfile::tempdir;
use whixpi_core::{
    DmmDocument, OutputFormat, ProcessingMetadata, SentenceRecord, SourceMetadata, StageRecord,
    TimingStatus, ValidationSummary, WarningRecord, WordRecord,
};
use whixpi_export::{
    export_all, export_all_with_word_srt, export_single, exporter_for, write_dmm_package,
};
use zip::{CompressionMethod, ZipArchive};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

fn golden_doc() -> DmmDocument {
    let mut stages = BTreeMap::new();
    stages.insert(
        "alignment".to_string(),
        StageRecord {
            status: "success".to_string(),
            code: None,
            message: None,
            duration_ms: Some(312),
        },
    );

    DmmDocument {
        schema_version: "1.0".to_string(),
        source: SourceMetadata {
            file_name: "Temel Edit ğüşiöçĞÜŞİÖÇ.mp4".to_string(),
            language: "tr".to_string(),
            duration_seconds: Some(15.6789),
        },
        status: "success".to_string(),
        warnings: vec![WarningRecord {
            code: "test_warn".to_string(),
            message: "Synthetic warning for contract verification.".to_string(),
            stage: Some("vad".to_string()),
        }],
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
            ffmpeg_source: "bundled".to_string(),
            ffmpeg_executable: r"C:\Users\PrivateName\bin\ffmpeg.exe".to_string(),
            gpu_name: None,
            compute_type: Some("int8".to_string()),
        },
        sentences: vec![
            SentenceRecord {
                id: 50,
                text: "Merhaba, \"İstanbul\" ve ğüşiöçĞÜŞİÖÇ!".to_string(),
                start: Some(0.1234),
                end: Some(1.6789),
                speaker: Some("Konuşmacı 1".to_string()),
            },
            SentenceRecord {
                id: 51,
                text: "3. bölümde Anthropic'te çalıştık.".to_string(),
                start: Some(2.0),
                end: Some(4.5),
                speaker: None,
            },
        ],
        words: vec![
            WordRecord::from_raw(
                0,
                "Merhaba,".to_string(),
                Some(-0.0),
                Some(0.4567),
                Some(1.25), // clamped to 1.0
            ),
            WordRecord::from_raw(
                0,
                "\"İstanbul\"".to_string(),
                Some(0.5004),
                Some(1.2345),
                Some(0.8426),
            ),
            WordRecord::from_raw(
                0,
                "ğüşiöçĞÜŞİÖÇ".to_string(),
                Some(1.3001),
                Some(1.6789),
                Some(-0.2), // clamped to 0.0
            ),
            WordRecord::from_raw(0, "eksik-baslangic".to_string(), None, Some(2.1234), None),
            WordRecord::from_raw(0, "eksik-bitis".to_string(), Some(2.5), None, None),
            WordRecord::from_raw(0, "ikisi-eksik".to_string(), None, None, None),
            WordRecord::from_raw(0, "ters".to_string(), Some(3.9), Some(3.1), Some(0.4)),
            WordRecord::from_raw(
                0,
                "nan-baslangic".to_string(),
                Some(f64::NAN),
                Some(4.0),
                Some(f64::NAN),
            ),
            WordRecord::from_raw(
                0,
                "inf-bitis".to_string(),
                Some(4.1),
                Some(f64::INFINITY),
                Some(f64::NEG_INFINITY),
            ),
            WordRecord::from_raw(0, "negatif-baslangic".to_string(), Some(-0.5), None, None),
            WordRecord::from_raw(0, "negatif-bitis".to_string(), None, Some(-1.25), None),
        ],
        validation: ValidationSummary::default(),
    }
}

fn assert_no_bom(path: &Path) -> TestResult {
    let bytes = fs::read(path)?;
    assert!(
        !bytes.starts_with(&UTF8_BOM),
        "UTF-8 BOM detected in {}",
        path.display()
    );
    Ok(())
}

fn verify_xml_well_formed(xml: &str) -> TestResult {
    assert!(
        !xml.as_bytes().starts_with(&UTF8_BOM),
        "XML entry must not start with UTF-8 BOM"
    );
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event() {
            Ok(Event::Eof) => return Ok(()),
            Ok(_) => {}
            Err(err) => return Err(format!("malformed XML: {err}").into()),
        }
    }
}

#[test]
fn all_text_outputs_are_utf8_without_bom_even_when_input_has_feff() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("bom_guard");
    let mut doc = golden_doc();
    doc.sentences[0].text = format!("\u{FEFF}{}", doc.sentences[0].text);
    doc.words[0].word = format!("\u{FEFF}{}", doc.words[0].word);

    let formats = [
        OutputFormat::DmmPackage,
        OutputFormat::SentenceSrt,
        OutputFormat::WordSrt,
        OutputFormat::PlainTxt,
        OutputFormat::TimedTxt,
        OutputFormat::Vtt,
        OutputFormat::AssKaraoke,
        OutputFormat::Lrc,
        OutputFormat::Markdown,
    ];
    let paths = export_all(&doc, &formats, &stem)?;
    assert_eq!(paths.len(), 11); // 3 DMM files + 8 text/subtitle formats

    for path in &paths {
        assert_no_bom(path)?;
        let content = fs::read_to_string(path)?;
        assert!(
            !content.starts_with('\u{FEFF}'),
            "leading FEFF leaked into {}",
            path.display()
        );
    }
    Ok(())
}

#[test]
fn timing_json_and_words_csv_have_strict_1_to_1_parity() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("parity_case");
    let paths = write_dmm_package(&golden_doc(), &stem)?;
    assert_eq!(paths.len(), 3);

    let timing_raw = fs::read_to_string(&paths[1])?;
    assert!(!timing_raw.contains("NaN"));
    assert!(!timing_raw.contains("Infinity"));
    assert!(!timing_raw.contains("-0.0"));

    let timing_json: Value = serde_json::from_str(&timing_raw)?;
    assert_eq!(timing_json["schema_version"], "1.0");
    let json_words = timing_json["words"]
        .as_array()
        .ok_or("timing JSON words must be an array")?;

    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(true)
        .from_path(&paths[2])?;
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
    let csv_rows: Vec<csv::StringRecord> = rdr.records().collect::<std::result::Result<_, _>>()?;
    assert_eq!(csv_rows.len(), json_words.len());
    assert_eq!(csv_rows.len(), 11);

    for (idx, (row, jw)) in csv_rows.iter().zip(json_words.iter()).enumerate() {
        let expected_id = (idx + 1).to_string();
        assert_eq!(row.get(0), Some(expected_id.as_str()));
        assert_eq!(jw["id"].as_u64(), Some((idx + 1) as u64));
        assert_eq!(row.get(1), jw["word"].as_str());
        assert_eq!(row.get(5), jw["timing_status"].as_str());

        for (col, key) in [(2, "start"), (3, "end"), (4, "alignment_score")] {
            let csv_cell = row.get(col).ok_or("missing CSV column")?;
            let jval = &jw[key];
            if jval.is_null() {
                assert_eq!(csv_cell, "", "row {idx} col {key} must be empty for null");
            } else {
                let jf = jval.as_f64().ok_or("expected JSON number")?;
                let cf: f64 = csv_cell.parse()?;
                assert!((jf - cf).abs() == 0.0, "row {idx} col {key}: {jf} != {cf}");
                let scaled = cf * 1000.0;
                assert!(
                    (scaled - scaled.round()).abs() < 1e-6,
                    "row {idx} col {key} exceeded 3 decimal places: {csv_cell}"
                );
                if let Some((_, frac)) = csv_cell.split_once('.') {
                    assert!(
                        frac.len() <= 3,
                        "row {idx} col {key} printed >3 decimals: {csv_cell}"
                    );
                }
            }
        }
    }

    // Spot-check exact 3-decimal rounded values and clamping.
    assert_eq!(csv_rows[0].get(2), Some("0"));
    assert_eq!(csv_rows[0].get(3), Some("0.457"));
    assert_eq!(csv_rows[0].get(4), Some("1"));
    assert_eq!(csv_rows[1].get(1), Some("\"İstanbul\""));
    assert_eq!(csv_rows[1].get(2), Some("0.5"));
    assert_eq!(csv_rows[1].get(3), Some("1.235"));
    assert_eq!(csv_rows[1].get(4), Some("0.843"));
    assert_eq!(csv_rows[2].get(4), Some("0"));
    Ok(())
}

#[test]
fn missing_and_invalid_timings_are_never_fabricated_and_survive_roundtrip() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("no_fabricate");
    let paths = write_dmm_package(&golden_doc(), &stem)?;
    let timing_text = fs::read_to_string(&paths[1])?;
    let parsed: DmmDocument = serde_json::from_str(&timing_text)?;

    assert_eq!(parsed.validation.total_words, 11);
    assert_eq!(parsed.validation.timed_words, 3);
    assert_eq!(parsed.validation.untimed_words, 8);
    assert_eq!(parsed.validation.invalid_timing_words, 5);
    assert_eq!(
        parsed.validation.timed_words + parsed.validation.untimed_words,
        parsed.validation.total_words
    );
    assert_eq!(parsed.status, "success_with_warnings");

    // Verify exact timing statuses on disk.
    assert_eq!(parsed.words[3].timing_status, TimingStatus::MissingStart);
    assert_eq!(parsed.words[3].start, None);
    assert_eq!(parsed.words[4].timing_status, TimingStatus::MissingEnd);
    assert_eq!(parsed.words[4].end, None);
    assert_eq!(parsed.words[5].timing_status, TimingStatus::MissingBoth);
    assert_eq!(parsed.words[5].start, None);
    assert_eq!(parsed.words[5].end, None);
    assert_eq!(parsed.words[6].timing_status, TimingStatus::InvalidTiming);
    assert_eq!(parsed.words[6].start, Some(3.9));
    assert_eq!(parsed.words[6].end, Some(3.1));
    assert_eq!(parsed.words[7].timing_status, TimingStatus::InvalidTiming);
    assert_eq!(parsed.words[7].start, None);
    assert_eq!(parsed.words[8].timing_status, TimingStatus::InvalidTiming);
    assert_eq!(parsed.words[8].end, None);
    assert_eq!(parsed.words[9].timing_status, TimingStatus::InvalidTiming);
    assert_eq!(parsed.words[9].start, Some(-0.5));
    assert_eq!(parsed.words[10].timing_status, TimingStatus::InvalidTiming);
    assert_eq!(parsed.words[10].end, Some(-1.25));

    // Second export roundtrip must stay idempotent for InvalidTiming created from NaN/Inf.
    let stem2 = dir.path().join("no_fabricate_roundtrip");
    let paths2 = write_dmm_package(&parsed, &stem2)?;
    let parsed2: DmmDocument = serde_json::from_str(&fs::read_to_string(&paths2[1])?)?;
    assert_eq!(parsed2.validation, parsed.validation);
    assert_eq!(parsed2.words[7].timing_status, TimingStatus::InvalidTiming);
    assert_eq!(parsed2.words[8].timing_status, TimingStatus::InvalidTiming);

    // Word SRT must exclude all Missing* and InvalidTiming rows.
    let word_srt_paths = export_single(&parsed, OutputFormat::WordSrt, &stem)?;
    let word_srt = fs::read_to_string(&word_srt_paths[0])?;
    for excluded in [
        "eksik-baslangic",
        "eksik-bitis",
        "ikisi-eksik",
        "ters",
        "nan-baslangic",
        "inf-bitis",
        "negatif-baslangic",
        "negatif-bitis",
    ] {
        assert!(
            !word_srt.contains(excluded),
            "unexpected untimed/invalid word: {excluded}"
        );
    }
    assert!(word_srt.contains("1\n00:00:00,000 --> 00:00:00,457\nMerhaba,\n"));
    assert!(word_srt.contains("3\n00:00:01,300 --> 00:00:01,679\nğüşiöçĞÜŞİÖÇ\n"));
    Ok(())
}

#[test]
fn export_all_with_word_srt_isolates_chronos_branch_from_raw_dmm() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("branch_iso");
    let doc = golden_doc();
    let chronos_words = vec![
        WordRecord::from_raw(
            1,
            "Chronos-Bir".to_string(),
            Some(0.0),
            Some(0.5),
            Some(0.99),
        ),
        WordRecord::from_raw(
            2,
            "Chronos-İki".to_string(),
            Some(0.5),
            Some(1.3),
            Some(0.97),
        ),
    ];

    let paths = export_all_with_word_srt(
        &doc,
        Some(&chronos_words),
        &[OutputFormat::DmmPackage, OutputFormat::WordSrt],
        &stem,
    )?;
    assert_eq!(paths.len(), 4);

    let word_srt = fs::read_to_string(dir.path().join("branch_iso_kelime.srt"))?;
    assert!(word_srt.contains("Chronos-Bir"));
    assert!(word_srt.contains("Chronos-İki"));
    assert!(!word_srt.contains("Merhaba,"));

    let veri_json: Value = serde_json::from_str(&fs::read_to_string(
        dir.path().join("branch_iso_veri.json"),
    )?)?;
    let timing_json: Value = serde_json::from_str(&fs::read_to_string(
        dir.path().join("branch_iso_veri_timing.json"),
    )?)?;
    let csv_raw = fs::read_to_string(dir.path().join("branch_iso_veri_words.csv"))?;

    assert_eq!(veri_json["words"][0]["word"], "Merhaba,");
    assert_eq!(timing_json["words"][0]["word"], "Merhaba,");
    assert_eq!(timing_json["words"][0]["end"], 0.457);
    assert!(csv_raw.contains("Merhaba,"));
    assert!(!csv_raw.contains("Chronos-Bir"));
    assert!(!csv_raw.contains("Chronos-İki"));
    Ok(())
}

#[test]
fn docx_zip_validates_entries_and_escapes_xml_injection_and_controls() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("docx_inject");
    let mut doc = golden_doc();
    let payload = "<script>&\"'</script>\u{0000}\u{0008}\u{000B}\u{FFFE}\u{FFFF} ğüşiöç";
    doc.source.file_name = "Rapor & <Test> \"1\"'s.mp4".to_string();
    doc.sentences = vec![SentenceRecord {
        id: 1,
        text: payload.to_string(),
        start: Some(0.0),
        end: Some(2.0),
        speaker: Some("A&B<\"C\">'".to_string()),
    }];

    let out = export_single(&doc, OutputFormat::Docx, &stem)?;
    let mut archive = ZipArchive::new(fs::File::open(&out[0])?)?;
    assert_eq!(archive.len(), 3);

    for name in ["[Content_Types].xml", "_rels/.rels", "word/document.xml"] {
        let mut entry = archive.by_name(name)?;
        let mut xml = String::new();
        entry.read_to_string(&mut xml)?;
        verify_xml_well_formed(&xml)?;
        if name == "word/document.xml" {
            assert!(!xml.contains("<script>"));
            assert!(xml.contains("&lt;script&gt;&amp;&quot;&apos;&lt;/script&gt;"));
            assert!(xml.contains("A&amp;B&lt;&quot;C&quot;&gt;&apos;"));
            assert!(xml.contains("ğüşiöç"));
            assert!(!xml.contains('\u{0000}'));
            assert!(!xml.contains('\u{0008}'));
            assert!(!xml.contains('\u{000B}'));
            assert!(!xml.contains('\u{FFFE}'));
            assert!(!xml.contains('\u{FFFF}'));
        }
    }
    Ok(())
}

#[test]
fn odt_zip_places_stored_mimetype_first_and_escapes_xml_injection() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("odt_inject");
    let mut doc = golden_doc();
    doc.sentences = vec![SentenceRecord {
        id: 1,
        text: "<script>&\"'</script>\u{0007}\u{FFFF} İstanbul".to_string(),
        start: Some(1.0),
        end: Some(3.0),
        speaker: Some("Spk<1>&\"'".to_string()),
    }];

    let out = export_single(&doc, OutputFormat::Odt, &stem)?;
    let mut archive = ZipArchive::new(fs::File::open(&out[0])?)?;
    assert_eq!(archive.len(), 4);

    {
        let mut first = archive.by_index(0)?;
        assert_eq!(first.name()?.as_ref(), "mimetype");
        assert_eq!(first.compression(), CompressionMethod::Stored);
        let mut mime = String::new();
        first.read_to_string(&mut mime)?;
        assert_eq!(mime, "application/vnd.oasis.opendocument.text");
    }

    for name in ["META-INF/manifest.xml", "styles.xml", "content.xml"] {
        let mut entry = archive.by_name(name)?;
        let mut xml = String::new();
        entry.read_to_string(&mut xml)?;
        verify_xml_well_formed(&xml)?;
        if name == "styles.xml" {
            assert!(xml.contains(r#"style:use-window-font-color="true""#));
        }
        if name == "content.xml" {
            assert!(!xml.contains("<script>"));
            assert!(xml.contains("&lt;script&gt;&amp;&quot;&apos;&lt;/script&gt;"));
            assert!(xml.contains("Spk&lt;1&gt;&amp;&quot;&apos;"));
            assert!(xml.contains("İstanbul"));
            assert!(!xml.contains('\u{0007}'));
            assert!(!xml.contains('\u{FFFF}'));
        }
    }
    Ok(())
}

#[test]
fn ass_neutralizes_override_braces_newlines_and_speaker_commas() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("ass_inject");
    let mut doc = golden_doc();
    doc.sentences = vec![SentenceRecord {
        id: 1,
        text: r"{\pos(0,0)\c&H0000FF&}Enjeksiyon\ndeneme".to_string(),
        start: Some(0.0),
        end: Some(2.0),
        speaker: Some(r"Ali, {\b1}Veli".to_string()),
    }];
    doc.words = vec![WordRecord::from_raw(
        1,
        r"{\fs99}kelime".to_string(),
        Some(0.0),
        Some(1.0),
        Some(0.9),
    )];

    let out = export_single(&doc, OutputFormat::AssKaraoke, &stem)?;
    let ass = fs::read_to_string(&out[0])?;
    assert!(!ass.contains(r"{\pos("));
    assert!(!ass.contains(r"{\fs99}"));
    assert!(!ass.contains(r"{\b1}"));
    assert!(ass.contains(r"(\fs99)kelime"));
    assert!(ass.contains("Ali; (\\b1)Veli"));
    // Only WHIXPI's karaoke tag `{\kf100}` should appear in Dialogue lines.
    for line in ass.lines().filter(|l| l.starts_with("Dialogue:")) {
        assert!(line.contains(r"{\kf100}"));
        let after_kf = line.replace(r"{\kf100}", "");
        assert!(!after_kf.contains('{') && !after_kf.contains('}'));
    }
    Ok(())
}

#[test]
fn vtt_and_timed_txt_neutralize_injections_and_handle_missing_bounds() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("vtt_timed");
    let mut doc = golden_doc();
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "ilk --> ikinci\r\nüçüncü".to_string(),
            start: Some(0.0),
            end: Some(1.5),
            speaker: Some("<Spk>".to_string()),
        },
        SentenceRecord {
            id: 2,
            text: "zamansız satır".to_string(),
            start: None,
            end: Some(2.0),
            speaker: None,
        },
    ];

    let vtt_out = export_single(&doc, OutputFormat::Vtt, &stem)?;
    let vtt = fs::read_to_string(&vtt_out[0])?;
    assert!(vtt.starts_with("WEBVTT\n\n"));
    assert!(vtt.contains("<v Spk>ilk -&gt; ikinci\nüçüncü\n"));
    assert!(!vtt.contains("ilk --> ikinci"));
    assert!(!vtt.contains("zamansız satır"));

    let timed_out = export_single(&doc, OutputFormat::TimedTxt, &stem)?;
    let timed = fs::read_to_string(&timed_out[0])?;
    assert!(timed.contains("[--:--:--,---] zamansız satır [00:00:02,000]\n"));
    Ok(())
}

#[test]
fn ffmpeg_executable_never_leaks_local_paths_in_any_form() -> TestResult {
    let dir = tempdir()?;
    let cases = [
        ("bundled", r"C:\Users\Alice\ffmpeg.exe", "bundled"),
        ("system_path", "/usr/local/bin/ffmpeg", "system_path"),
        ("symphonia_native", "D:custom_path", "symphonia_native"),
        ("system_path", "private_ffmpeg_build.exe", "system_path"),
    ];

    for (idx, (source, exe, expected)) in cases.iter().enumerate() {
        let mut doc = golden_doc();
        doc.processing.ffmpeg_source = (*source).to_string();
        doc.processing.ffmpeg_executable = (*exe).to_string();
        let stem = dir.path().join(format!("ff_{idx}"));
        let paths = write_dmm_package(&doc, &stem)?;
        let timing_raw = fs::read_to_string(&paths[1])?;
        let timing: Value = serde_json::from_str(&timing_raw)?;
        assert_eq!(timing["processing"]["ffmpeg_executable"], *expected);
        assert!(!timing_raw.contains("Alice"));
        assert!(!timing_raw.contains("private_ffmpeg_build"));
    }
    Ok(())
}

#[test]
fn long_over_one_hour_timestamps_format_without_dropping_hours() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("long_media");
    let mut doc = golden_doc();
    doc.source.duration_seconds = Some(3700.0);
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "Bir saat geçti.".to_string(),
            start: Some(3661.25),
            end: Some(3663.5),
            speaker: Some("Anlatıcı".to_string()),
        },
        SentenceRecord {
            id: 2,
            text: "İki buçuk saat geçti.".to_string(),
            start: Some(9061.789),
            end: Some(9064.123),
            speaker: Some("Anlatıcı".to_string()),
        },
    ];
    doc.words = vec![WordRecord::from_raw(
        1,
        "geçti.".to_string(),
        Some(3661.25),
        Some(3663.5),
        Some(0.95),
    )];

    export_all(
        &doc,
        &[
            OutputFormat::SentenceSrt,
            OutputFormat::Vtt,
            OutputFormat::AssKaraoke,
            OutputFormat::TimedTxt,
            OutputFormat::Lrc,
            OutputFormat::Markdown,
        ],
        &stem,
    )?;

    assert!(
        fs::read_to_string(dir.path().join("long_media_cumle.srt"))?
            .contains("01:01:01,250 --> 01:01:03,500")
    );
    assert!(
        fs::read_to_string(dir.path().join("long_media.vtt"))?
            .contains("01:01:01.250 --> 01:01:03.500")
    );
    assert!(
        fs::read_to_string(dir.path().join("long_media.ass"))?
            .contains("Dialogue: 0,1:01:01.25,1:01:03.50,")
    );
    let timed_txt = fs::read_to_string(dir.path().join("long_media_zamanli.txt"))?;
    assert!(timed_txt.contains("[01:01:01,250] Bir saat geçti. [01:01:03,500]\n"));
    assert!(timed_txt.contains("[02:31:01,789] İki buçuk saat geçti. [02:31:04,123]\n"));
    assert!(
        fs::read_to_string(dir.path().join("long_media.lrc"))?
            .contains("[61:01.25] Bir saat geçti.")
    );
    assert!(
        fs::read_to_string(dir.path().join("long_media.md"))?
            .contains("**[61:01] Anlatıcı:** Bir saat geçti.")
    );
    Ok(())
}

#[test]
fn all_11_exporters_dedup_and_dot_stem_guards() -> TestResult {
    let dir = tempdir()?;
    let doc = golden_doc();
    let stem = dir.path().join("video.final.v2");

    let all_formats = [
        (OutputFormat::DmmPackage, "json"),
        (OutputFormat::SentenceSrt, "srt"),
        (OutputFormat::WordSrt, "srt"),
        (OutputFormat::PlainTxt, "txt"),
        (OutputFormat::TimedTxt, "txt"),
        (OutputFormat::Vtt, "vtt"),
        (OutputFormat::AssKaraoke, "ass"),
        (OutputFormat::Lrc, "lrc"),
        (OutputFormat::Markdown, "md"),
        (OutputFormat::Docx, "docx"),
        (OutputFormat::Odt, "odt"),
    ];

    for (fmt, ext) in all_formats {
        let exp = exporter_for(fmt);
        assert_eq!(exp.format(), fmt);
        assert_eq!(exp.extension(), ext);
        let written = exp.export(&doc, &stem)?;
        for path in &written {
            assert!(
                path.to_string_lossy().contains("video.final.v2"),
                "dot stem was stripped in {}",
                path.display()
            );
            assert!(path.exists());
        }
    }

    let dedup = export_all(
        &doc,
        &[
            OutputFormat::Markdown,
            OutputFormat::PlainTxt,
            OutputFormat::Markdown,
        ],
        &stem,
    )?;
    assert_eq!(dedup.len(), 2);
    assert!(dedup[0].to_string_lossy().ends_with("video.final.v2.md"));
    assert!(
        dedup[1]
            .to_string_lossy()
            .ends_with("video.final.v2_duz_metin.txt")
    );

    assert!(export_single(&doc, OutputFormat::PlainTxt, Path::new("")).is_err());
    assert!(export_single(&doc, OutputFormat::PlainTxt, Path::new("dir/")).is_err());
    assert!(export_single(&doc, OutputFormat::PlainTxt, Path::new(r"dir\")).is_err());
    Ok(())
}

#[test]
fn markdown_splits_paragraphs_on_speaker_change_and_gap_and_escapes_yaml() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("md_case");
    let mut doc = golden_doc();
    doc.source.file_name = "Soru: \"Cevap\" ğüşiöç.mp4".to_string();
    doc.sentences = vec![
        SentenceRecord {
            id: 1,
            text: "Birinci cümle.".to_string(),
            start: Some(0.0),
            end: Some(1.0),
            speaker: Some("A".to_string()),
        },
        SentenceRecord {
            id: 2,
            text: "İkinci cümle.".to_string(),
            start: Some(1.2),
            end: Some(2.0),
            speaker: Some("B".to_string()),
        },
        SentenceRecord {
            id: 3,
            text: "Boşluktan sonra.".to_string(),
            start: Some(5.0),
            end: Some(6.0),
            speaker: Some("B".to_string()),
        },
    ];

    let out = export_single(&doc, OutputFormat::Markdown, &stem)?;
    let md = fs::read_to_string(&out[0])?;
    assert!(md.contains("source: \"Soru: \\\"Cevap\\\" ğüşiöç.mp4\""));
    assert!(md.contains("**[00:00] A:** Birinci cümle.\n\n"));
    assert!(md.contains("**[00:01] B:** İkinci cümle.\n\n"));
    assert!(md.contains("**[00:05] B:** Boşluktan sonra.\n\n"));

    // Word-only fallback when sentences is empty.
    doc.sentences.clear();
    let out_w = export_single(
        &doc,
        OutputFormat::Markdown,
        &dir.path().join("md_words_only"),
    )?;
    let md_w = fs::read_to_string(&out_w[0])?;
    assert!(md_w.contains("**[00:00]** Merhaba, \"İstanbul\" ğüşiöçĞÜŞİÖÇ"));
    Ok(())
}
