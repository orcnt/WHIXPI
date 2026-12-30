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
use zip::{CompressionMethod, ZipArchive};

use crate::{export_all, export_all_with_word_srt, export_single, exporter_for, write_dmm_package};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

fn sample_doc() -> DmmDocument {
    let mut stages = BTreeMap::new();
    stages.insert(
        "alignment".to_string(),
        StageRecord {
            status: "success".to_string(),
            code: None,
            message: None,
            duration_ms: Some(420),
        },
    );

    DmmDocument {
        schema_version: "0.9".to_string(),
        source: SourceMetadata {
            file_name: "Temel Edit ğüşiöçĞÜŞİÖÇ.mp4".to_string(),
            language: "tr".to_string(),
            duration_seconds: Some(12.3456),
        },
        status: "success".to_string(),
        warnings: vec![WarningRecord {
            code: "vad_unavailable".to_string(),
            message: "Energy VAD fallback used.".to_string(),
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
            ffmpeg_executable: r"C:\Users\SecretUser\AppData\Local\ffmpeg.exe".to_string(),
            gpu_name: None,
            compute_type: Some("int8".to_string()),
        },
        sentences: vec![
            SentenceRecord {
                id: 99,
                text: "Merhaba, dünya! ğüşiöç ĞÜŞİÖÇ.".to_string(),
                start: Some(0.0),
                end: Some(1.6),
                speaker: Some("Konuşmacı 1".to_string()),
            },
            SentenceRecord {
                id: 100,
                text: "3. videosu başlıyor.".to_string(),
                start: Some(2.0),
                end: Some(4.5),
                speaker: None,
            },
        ],
        words: vec![
            WordRecord::from_raw(
                0,
                "Türkçe, virgüllü".to_string(),
                Some(0.0),
                Some(0.45),
                Some(0.91),
            ),
            WordRecord::from_raw(
                0,
                "ğüşiöçĞÜŞİÖÇ".to_string(),
                Some(0.5),
                Some(1.2),
                Some(0.84),
            ),
            WordRecord::from_raw(0, "başlangıç-yok".to_string(), None, Some(1.5), None),
            WordRecord::from_raw(0, "bitiş-yok".to_string(), Some(1.6), None, None),
            WordRecord::from_raw(0, "ikisi-yok".to_string(), None, None, None),
            WordRecord::from_raw(0, "ters-zaman".to_string(), Some(3.0), Some(2.5), Some(0.5)),
            WordRecord::from_raw(
                0,
                "nan-zaman".to_string(),
                Some(f64::NAN),
                Some(3.4),
                Some(f64::INFINITY),
            ),
            WordRecord::from_raw(
                0,
                "inf-zaman".to_string(),
                Some(3.5),
                Some(f64::INFINITY),
                None,
            ),
        ],
        validation: ValidationSummary::default(),
    }
}

fn assert_no_utf8_bom(path: &Path) -> TestResult {
    let bytes = fs::read(path)?;
    assert!(
        !bytes.starts_with(&[0xEF, 0xBB, 0xBF]),
        "file must not start with UTF-8 BOM: {}",
        path.display()
    );
    Ok(())
}

fn verify_xml_well_formed(xml: &str) -> TestResult {
    let mut reader = Reader::from_str(xml);
    loop {
        match reader.read_event() {
            Ok(Event::Eof) => return Ok(()),
            Ok(_) => {}
            Err(e) => return Err(format!("invalid XML: {e}").into()),
        }
    }
}

#[test]
fn dmm_package_enforces_schema_1_0_no_bom_and_csv_json_parity() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("Temel Edit ğüşiöç.v1");
    let paths = write_dmm_package(&sample_doc(), &stem)?;
    assert_eq!(paths.len(), 3);

    let veri_path = &paths[0];
    let timing_path = &paths[1];
    let csv_path = &paths[2];

    assert!(
        veri_path
            .to_string_lossy()
            .ends_with("Temel Edit ğüşiöç.v1_veri.json")
    );
    assert!(
        timing_path
            .to_string_lossy()
            .ends_with("Temel Edit ğüşiöç.v1_veri_timing.json")
    );
    assert!(
        csv_path
            .to_string_lossy()
            .ends_with("Temel Edit ğüşiöç.v1_veri_words.csv")
    );

    for p in &paths {
        assert_no_utf8_bom(p)?;
    }

    let timing_text = fs::read_to_string(timing_path)?;
    let timing_json: Value = serde_json::from_str(&timing_text)?;
    let veri_text = fs::read_to_string(veri_path)?;
    let veri_json: Value = serde_json::from_str(&veri_text)?;

    assert_eq!(timing_json["schema_version"], "1.0");
    assert_eq!(veri_json["schema_version"], "1.0");
    assert_eq!(timing_json["status"], "success_with_warnings");
    assert_eq!(timing_json["processing"]["ffmpeg_executable"], "bundled");
    assert!(!timing_text.contains("SecretUser"));
    assert!(!veri_text.contains("SecretUser"));
    assert!(!timing_text.contains("ffmpeg.exe"));
    assert!(!veri_text.contains("ffmpeg.exe"));

    // Sentence IDs re-indexed 1-based.
    assert_eq!(timing_json["sentences"][0]["id"], 1);
    assert_eq!(timing_json["sentences"][1]["id"], 2);

    // Validation summary counts match v1 contract (untimed_words includes invalid_timing_words).
    assert_eq!(timing_json["validation"]["total_words"], 8);
    assert_eq!(timing_json["validation"]["timed_words"], 2);
    assert_eq!(timing_json["validation"]["untimed_words"], 6);
    assert_eq!(timing_json["validation"]["invalid_timing_words"], 3);
    assert_eq!(timing_json["validation"]["warning_count"], 1);
    assert_eq!(
        timing_json["validation"]["timed_words"]
            .as_u64()
            .unwrap_or(0)
            + timing_json["validation"]["untimed_words"]
                .as_u64()
                .unwrap_or(0),
        timing_json["validation"]["total_words"]
            .as_u64()
            .unwrap_or(u64::MAX)
    );

    // Verify finite/null representation (no NaN/Infinity).
    let words_json = timing_json["words"]
        .as_array()
        .ok_or("words must be an array")?;
    assert_eq!(words_json.len(), 8);
    assert_eq!(words_json[2]["timing_status"], "missing_start");
    assert!(words_json[2]["start"].is_null());
    assert_eq!(words_json[3]["timing_status"], "missing_end");
    assert!(words_json[3]["end"].is_null());
    assert_eq!(words_json[4]["timing_status"], "missing_both");
    assert_eq!(words_json[5]["timing_status"], "invalid_timing");
    assert_eq!(words_json[5]["start"], 3.0);
    assert_eq!(words_json[5]["end"], 2.5);
    assert_eq!(words_json[6]["timing_status"], "invalid_timing");
    assert!(words_json[6]["start"].is_null());
    assert!(words_json[6]["alignment_score"].is_null());
    assert_eq!(words_json[7]["timing_status"], "invalid_timing");
    assert!(words_json[7]["end"].is_null());

    // CSV header, row count, IDs, order, Turkish UTF-8, and empty null fields match JSON 1:1.
    let mut rdr = csv::ReaderBuilder::new()
        .has_headers(true)
        .from_path(csv_path)?;
    let headers = rdr.headers()?.clone();
    assert_eq!(
        headers.iter().collect::<Vec<_>>(),
        vec![
            "id",
            "word",
            "start",
            "end",
            "alignment_score",
            "timing_status"
        ]
    );

    let rows: Vec<csv::StringRecord> = rdr.records().collect::<std::result::Result<_, _>>()?;
    assert_eq!(rows.len(), words_json.len());

    for (idx, (row, jword)) in rows.iter().zip(words_json.iter()).enumerate() {
        let expected_id = (idx + 1).to_string();
        assert_eq!(row.get(0), Some(expected_id.as_str()));
        assert_eq!(jword["id"], idx + 1);
        assert_eq!(row.get(1), jword["word"].as_str());
        assert_eq!(row.get(5), jword["timing_status"].as_str());
        if jword["start"].is_null() {
            assert_eq!(row.get(2), Some(""));
        }
        if jword["end"].is_null() {
            assert_eq!(row.get(3), Some(""));
        }
        if jword["alignment_score"].is_null() {
            assert_eq!(row.get(4), Some(""));
        }
    }

    assert_eq!(rows[0].get(1), Some("Türkçe, virgüllü"));
    assert_eq!(rows[1].get(1), Some("ğüşiöçĞÜŞİÖÇ"));
    assert_eq!(rows[2].get(2), Some(""));
    assert_eq!(rows[2].get(5), Some("missing_start"));
    assert_eq!(rows[5].get(5), Some("invalid_timing"));
    assert_eq!(rows[5].get(2), Some("3"));
    assert_eq!(rows[5].get(3), Some("2.5"));
    assert_eq!(rows[6].get(2), Some(""));
    assert_eq!(rows[6].get(4), Some(""));

    Ok(())
}

#[test]
fn ffmpeg_executable_without_slashes_is_also_sanitized() -> TestResult {
    let dir = tempdir()?;
    let mut doc = sample_doc();
    doc.processing.ffmpeg_source = "system_path".to_string();
    doc.processing.ffmpeg_executable = "my_private_custom_ffmpeg.exe".to_string();

    let paths = write_dmm_package(&doc, &dir.path().join("check"))?;
    let json: Value = serde_json::from_str(&fs::read_to_string(&paths[1])?)?;
    assert_eq!(json["processing"]["ffmpeg_executable"], "system_path");
    Ok(())
}

#[test]
fn subtitle_and_text_exporters_produce_spec_compliant_utf8_outputs() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("ornek");
    let doc = sample_doc();

    let formats = [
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
    assert_eq!(paths.len(), formats.len());
    for p in &paths {
        assert_no_utf8_bom(p)?;
    }

    // Sentence SRT
    let s_srt = fs::read_to_string(dir.path().join("ornek_cumle.srt"))?;
    assert!(
        s_srt.starts_with("1\n00:00:00,000 --> 00:00:01,600\nMerhaba, dünya! ğüşiöç ĞÜŞİÖÇ.\n")
    );
    assert!(s_srt.contains("2\n00:00:02,000 --> 00:00:04,500\n3. videosu başlıyor.\n"));

    // Word SRT (only the 2 Timed words!)
    let w_srt = fs::read_to_string(dir.path().join("ornek_kelime.srt"))?;
    assert!(w_srt.contains("1\n00:00:00,000 --> 00:00:00,450\nTürkçe, virgüllü\n"));
    assert!(w_srt.contains("2\n00:00:00,500 --> 00:00:01,200\nğüşiöçĞÜŞİÖÇ\n"));
    assert!(!w_srt.contains("başlangıç-yok"));
    assert!(!w_srt.contains("ters-zaman"));
    assert!(!w_srt.contains("3\n"));

    // Plain TXT
    let plain = fs::read_to_string(dir.path().join("ornek_duz_metin.txt"))?;
    assert_eq!(
        plain,
        "Merhaba, dünya! ğüşiöç ĞÜŞİÖÇ. 3. videosu başlıyor.\n"
    );

    // Timed TXT (v1 format: [HH:MM:SS,mmm] metin [HH:MM:SS,mmm])
    let timed = fs::read_to_string(dir.path().join("ornek_zamanli.txt"))?;
    assert!(timed.contains("[00:00:00,000] Merhaba, dünya! ğüşiöç ĞÜŞİÖÇ. [00:00:01,600]\n"));
    assert!(timed.contains("[00:00:02,000] 3. videosu başlıyor. [00:00:04,500]\n"));

    // VTT
    let vtt = fs::read_to_string(dir.path().join("ornek.vtt"))?;
    assert!(vtt.starts_with("WEBVTT\n\n"));
    assert!(vtt.contains(
        "00:00:00.000 --> 00:00:01.600\n<v Konuşmacı 1>Merhaba, dünya! ğüşiöç ĞÜŞİÖÇ.\n"
    ));
    assert!(vtt.contains("00:00:02.000 --> 00:00:04.500\n3. videosu başlıyor.\n"));

    // ASS Karaoke
    let ass = fs::read_to_string(dir.path().join("ornek.ass"))?;
    assert!(ass.contains("[Script Info]"));
    assert!(ass.contains("ScriptType: v4.00+"));
    assert!(ass.contains("[V4+ Styles]"));
    assert!(ass.contains("[Events]"));
    assert!(ass.contains(r"{\kf45}Türkçe, virgüllü"));
    assert!(ass.contains(r"{\kf70}ğüşiöçĞÜŞİÖÇ"));
    assert!(ass.contains(r"{\kf250}3. videosu başlıyor."));

    // LRC
    let lrc = fs::read_to_string(dir.path().join("ornek.lrc"))?;
    assert!(lrc.contains("[ti:Temel Edit ğüşiöçĞÜŞİÖÇ]"));
    assert!(lrc.contains("[la:tr]"));
    assert!(lrc.contains("[00:00.00] Merhaba, dünya! ğüşiöç ĞÜŞİÖÇ."));
    assert!(lrc.contains("[00:02.00] 3. videosu başlıyor."));

    // Markdown with Obsidian YAML frontmatter
    let md = fs::read_to_string(dir.path().join("ornek.md"))?;
    assert!(md.starts_with("---\n"));
    for required_key in [
        "title:",
        "source:",
        "language:",
        "mode:",
        "model:",
        "duration_seconds:",
        "word_count: 8",
        "schema: \"1.0\"",
    ] {
        assert!(
            md.contains(required_key),
            "missing frontmatter key: {required_key}"
        );
    }
    assert!(md.contains("**[00:00] Konuşmacı 1:** Merhaba, dünya! ğüşiöç ĞÜŞİÖÇ."));
    assert!(md.contains("**[00:02]** 3. videosu başlıyor."));

    Ok(())
}

#[test]
fn docx_and_odt_escape_xml_entities_and_produce_valid_archives() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("xml_escape_test");
    let mut doc = sample_doc();
    let injection = r#"<script>alert("x")</script> & 'tek' ğüşiöçĞÜŞİÖÇ"#;
    doc.source.file_name = r#"A & B <"test">'s.mp4"#.to_string();
    doc.sentences = vec![SentenceRecord {
        id: 1,
        text: injection.to_string(),
        start: Some(0.0),
        end: Some(2.0),
        speaker: Some("A&B<C>".to_string()),
    }];

    // DOCX
    let docx_paths = export_single(&doc, OutputFormat::Docx, &stem)?;
    assert_eq!(docx_paths.len(), 1);
    let docx_file = fs::File::open(&docx_paths[0])?;
    let mut docx_zip = ZipArchive::new(docx_file)?;

    for entry_name in ["[Content_Types].xml", "_rels/.rels", "word/document.xml"] {
        let mut entry = docx_zip.by_name(entry_name)?;
        let mut content = String::new();
        entry.read_to_string(&mut content)?;
        verify_xml_well_formed(&content)?;
        if entry_name == "word/document.xml" {
            assert!(!content.contains("<script>"));
            assert!(content.contains("&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt;"));
            assert!(content.contains("&amp; &apos;tek&apos; ğüşiöçĞÜŞİÖÇ"));
        }
    }

    // ODT
    let odt_paths = export_single(&doc, OutputFormat::Odt, &stem)?;
    assert_eq!(odt_paths.len(), 1);
    let odt_file = fs::File::open(&odt_paths[0])?;
    let mut odt_zip = ZipArchive::new(odt_file)?;

    // First entry MUST be uncompressed `mimetype`.
    let mut mime_entry = odt_zip.by_index(0)?;
    assert_eq!(mime_entry.name()?.as_ref(), "mimetype");
    assert_eq!(mime_entry.compression(), CompressionMethod::Stored);
    let mut mime_str = String::new();
    mime_entry.read_to_string(&mut mime_str)?;
    assert_eq!(mime_str, "application/vnd.oasis.opendocument.text");
    drop(mime_entry);

    for entry_name in ["META-INF/manifest.xml", "content.xml"] {
        let mut entry = odt_zip.by_name(entry_name)?;
        let mut content = String::new();
        entry.read_to_string(&mut content)?;
        verify_xml_well_formed(&content)?;
        if entry_name == "content.xml" {
            assert!(!content.contains("<script>"));
            assert!(content.contains("&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt;"));
            assert!(content.contains("&amp; &apos;tek&apos; ğüşiöçĞÜŞİÖÇ"));
        }
    }

    Ok(())
}

#[test]
fn exporter_trait_and_deduplication_and_empty_stem_guard() -> TestResult {
    let dir = tempdir()?;
    let doc = sample_doc();
    let stem = dir.path().join("trait_test");

    let exp = exporter_for(OutputFormat::SentenceSrt);
    assert_eq!(exp.format(), OutputFormat::SentenceSrt);
    assert_eq!(exp.extension(), "srt");
    let out = exp.export(&doc, &stem)?;
    assert_eq!(out.len(), 1);
    assert!(out[0].exists());

    let dup_out = export_all(
        &doc,
        &[
            OutputFormat::PlainTxt,
            OutputFormat::PlainTxt,
            OutputFormat::Lrc,
        ],
        &stem,
    )?;
    assert_eq!(dup_out.len(), 2);

    let empty_err = write_dmm_package(&doc, Path::new(""));
    assert!(empty_err.is_err());

    let trailing_slash = export_single(&doc, OutputFormat::PlainTxt, Path::new("out/"));
    assert!(trailing_slash.is_err());

    // Ensure TimingStatus import stays exercised directly.
    assert_eq!(TimingStatus::MissingStart.as_str(), "missing_start");

    Ok(())
}

#[test]
fn export_all_with_word_srt_isolates_word_srt_from_raw_dmm_package() -> TestResult {
    let dir = tempdir()?;
    let doc = sample_doc();
    let stem = dir.path().join("isolated");

    let bridged_words = vec![
        WordRecord::from_raw(
            1,
            "bridged_bir".to_string(),
            Some(0.0),
            Some(0.49),
            Some(0.99),
        ),
        WordRecord::from_raw(
            2,
            "bridged_iki".to_string(),
            Some(0.49),
            Some(1.30),
            Some(0.98),
        ),
    ];

    let paths = export_all_with_word_srt(
        &doc,
        Some(&bridged_words),
        &[OutputFormat::DmmPackage, OutputFormat::WordSrt],
        &stem,
    )?;
    assert_eq!(paths.len(), 4);

    let word_srt = fs::read_to_string(dir.path().join("isolated_kelime.srt"))?;
    assert!(word_srt.contains("1\n00:00:00,000 --> 00:00:00,490\nbridged_bir\n"));
    assert!(word_srt.contains("2\n00:00:00,490 --> 00:00:01,300\nbridged_iki\n"));
    assert!(!word_srt.contains("Türkçe, virgüllü"));

    let veri_json: Value =
        serde_json::from_str(&fs::read_to_string(dir.path().join("isolated_veri.json"))?)?;
    let timing_json: Value = serde_json::from_str(&fs::read_to_string(
        dir.path().join("isolated_veri_timing.json"),
    )?)?;
    let csv_text = fs::read_to_string(dir.path().join("isolated_veri_words.csv"))?;

    assert_eq!(veri_json["words"][0]["word"], "Türkçe, virgüllü");
    assert_eq!(timing_json["words"][0]["word"], "Türkçe, virgüllü");
    assert_eq!(timing_json["words"][0]["end"], 0.45);
    assert!(csv_text.contains("Türkçe, virgüllü"));
    assert!(!csv_text.contains("bridged_bir"));

    Ok(())
}

#[test]
fn restored_invalid_timing_counts_toward_untimed_words_v1_invariant() -> TestResult {
    let dir = tempdir()?;
    let mut doc = sample_doc();
    doc.words = vec![
        WordRecord::from_raw(1, "saglam".to_string(), Some(0.1), Some(0.4), Some(0.9)),
        WordRecord::from_raw(2, "eksik".to_string(), None, Some(0.7), None),
        WordRecord {
            id: 3,
            word: "zorla-gecersiz".to_string(),
            start: Some(1.0),
            end: Some(1.5),
            alignment_score: Some(0.5),
            timing_status: TimingStatus::InvalidTiming,
        },
    ];

    let paths = write_dmm_package(&doc, &dir.path().join("restored_invalid"))?;
    let timing_json: Value = serde_json::from_str(&fs::read_to_string(&paths[1])?)?;
    assert_eq!(timing_json["validation"]["total_words"], 3);
    assert_eq!(timing_json["validation"]["timed_words"], 1);
    assert_eq!(timing_json["validation"]["untimed_words"], 2);
    assert_eq!(timing_json["validation"]["invalid_timing_words"], 1);
    assert_eq!(timing_json["status"], "success_with_warnings");
    assert_eq!(timing_json["words"][2]["timing_status"], "invalid_timing");
    Ok(())
}

#[test]
fn prose_paragraphs_group_cleanly_without_mid_sentence_splits_or_office_timestamps() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("okunabilir_metin");
    let mut doc = sample_doc();
    doc.sentences = vec![
        // Split across two subtitle cues mid-sentence + Turkish ordinal & abbreviation.
        SentenceRecord {
            id: 1,
            text: "Efendim merhabalar, 3. bölümde ör. temel".to_string(),
            start: Some(0.0),
            end: Some(2.4),
            speaker: None,
        },
        SentenceRecord {
            id: 2,
            text: "kavramlara bakıyoruz.".to_string(),
            start: Some(2.5),
            end: Some(3.8),
            speaker: None,
        },
        SentenceRecord {
            id: 3,
            text: "İkinci cümle burada bitiyor.".to_string(),
            start: Some(4.0),
            end: Some(5.5),
            speaker: None,
        },
        SentenceRecord {
            id: 4,
            text: "Üçüncü cümle de aynı paragrafta.".to_string(),
            start: Some(5.7),
            end: Some(7.2),
            speaker: None,
        },
        SentenceRecord {
            id: 5,
            text: "Dördüncü cümle paragrafı kapatır!".to_string(),
            start: Some(7.4),
            end: Some(9.0),
            speaker: None,
        },
        // Fifth sentence starts a fresh paragraph after 4 sentences.
        SentenceRecord {
            id: 6,
            text: "Yeni paragraf buradan başlar.".to_string(),
            start: Some(9.3),
            end: Some(11.0),
            speaker: None,
        },
        // Long pause (>= 1.5s) after a sentence end also forces a clean paragraph break.
        SentenceRecord {
            id: 7,
            text: "Uzun nefesten sonra ayrı paragraf gelir.".to_string(),
            start: Some(13.2),
            end: Some(15.0),
            speaker: None,
        },
    ];

    let formats = [
        OutputFormat::PlainTxt,
        OutputFormat::Markdown,
        OutputFormat::Docx,
        OutputFormat::Odt,
    ];
    let paths = export_all(&doc, &formats, &stem)?;
    assert_eq!(paths.len(), 4);

    // Plain TXT: 3 paragraphs separated by blank lines, never broken mid-sentence.
    let plain = fs::read_to_string(dir.path().join("okunabilir_metin_duz_metin.txt"))?;
    let plain_paras: Vec<&str> = plain.trim().split("\n\n").collect();
    assert_eq!(
        plain_paras.len(),
        3,
        "expected 3 plain-text paragraphs: {plain_paras:?}"
    );
    assert!(
        plain_paras[0].contains("3. bölümde ör. temel kavramlara bakıyoruz."),
        "mid-sentence cue boundary, ordinal, or abbreviation was split: {:?}",
        plain_paras[0]
    );
    assert!(plain_paras[0].ends_with("Dördüncü cümle paragrafı kapatır!"));
    assert_eq!(plain_paras[1], "Yeni paragraf buradan başlar.");
    assert_eq!(plain_paras[2], "Uzun nefesten sonra ayrı paragraf gelir.");

    // Markdown: 3 timestamped prose paragraphs, timestamps preserved, no mid-sentence split.
    let md = fs::read_to_string(dir.path().join("okunabilir_metin.md"))?;
    assert!(
        md.contains("**[00:00]** Efendim merhabalar, 3. bölümde ör. temel kavramlara bakıyoruz.")
    );
    assert!(md.contains("**[00:09]** Yeni paragraf buradan başlar."));
    assert!(md.contains("**[00:13]** Uzun nefesten sonra ayrı paragraf gelir."));

    // DOCX: clean timestamp-free prose paragraphs.
    let docx_file = fs::File::open(dir.path().join("okunabilir_metin.docx"))?;
    let mut docx_zip = ZipArchive::new(docx_file)?;
    let mut docx_xml = String::new();
    docx_zip
        .by_name("word/document.xml")?
        .read_to_string(&mut docx_xml)?;
    verify_xml_well_formed(&docx_xml)?;
    assert!(docx_xml.contains("3. bölümde ör. temel kavramlara bakıyoruz."));
    assert!(docx_xml.contains("Yeni paragraf buradan başlar."));
    assert!(
        !docx_xml.contains("[00:00]"),
        "DOCX must not include inline timestamps"
    );
    assert!(
        !docx_xml.contains("[00:09]"),
        "DOCX must not include inline timestamps"
    );

    // ODT: clean timestamp-free prose paragraphs.
    let odt_file = fs::File::open(dir.path().join("okunabilir_metin.odt"))?;
    let mut odt_zip = ZipArchive::new(odt_file)?;
    let mut odt_xml = String::new();
    odt_zip
        .by_name("content.xml")?
        .read_to_string(&mut odt_xml)?;
    verify_xml_well_formed(&odt_xml)?;
    assert!(odt_xml.contains("3. bölümde ör. temel kavramlara bakıyoruz."));
    assert!(odt_xml.contains("Uzun nefesten sonra ayrı paragraf gelir."));
    assert!(
        !odt_xml.contains("[00:00]"),
        "ODT must not include inline timestamps"
    );
    assert!(
        !odt_xml.contains("[00:13]"),
        "ODT must not include inline timestamps"
    );

    Ok(())
}

#[test]
fn odt_uses_window_font_color_for_dark_mode_and_valid_styles_xml() -> TestResult {
    let dir = tempdir()?;
    let stem = dir.path().join("dark_theme_check");
    let doc = sample_doc();

    let paths = export_single(&doc, OutputFormat::Odt, &stem)?;
    let mut odt_zip = ZipArchive::new(fs::File::open(&paths[0])?)?;

    // Manifest must register styles.xml alongside content.xml.
    let mut manifest_xml = String::new();
    odt_zip
        .by_name("META-INF/manifest.xml")?
        .read_to_string(&mut manifest_xml)?;
    verify_xml_well_formed(&manifest_xml)?;
    assert!(manifest_xml.contains(r#"manifest:full-path="styles.xml""#));

    // styles.xml must declare window font color + language so LibreOffice dark mode stays legible.
    let mut styles_xml = String::new();
    odt_zip
        .by_name("styles.xml")?
        .read_to_string(&mut styles_xml)?;
    verify_xml_well_formed(&styles_xml)?;
    assert!(styles_xml.contains(r#"style:use-window-font-color="true""#));
    assert!(styles_xml.contains(r#"fo:language="tr" fo:country="TR""#));
    assert!(!styles_xml.contains("fo:color="));

    // content.xml automatic styles must also honor window font color with no fixed dark ink.
    let mut content_xml = String::new();
    odt_zip
        .by_name("content.xml")?
        .read_to_string(&mut content_xml)?;
    verify_xml_well_formed(&content_xml)?;
    assert!(content_xml.contains(r#"style:use-window-font-color="true""#));
    assert!(content_xml.contains(r#"style:parent-style-name="Standard""#));
    assert!(!content_xml.contains("fo:color="));

    Ok(())
}
