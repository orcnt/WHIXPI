use std::path::{Path, PathBuf};

use serde::Serialize;
use whixpi_core::{
    DmmDocument, ProcessingMetadata, Result, SentenceRecord, SourceMetadata, ValidationSummary,
    WarningRecord, WhixpiError, WordRecord,
};

use crate::util;

const CSV_HEADERS: [&str; 6] = [
    "id",
    "word",
    "start",
    "end",
    "alignment_score",
    "timing_status",
];

/// Backward-compatible `<stem>_veri.json` summary payload (strict JSON, UTF-8 without BOM).
#[derive(Debug, Serialize)]
struct LegacyVeriJson<'a> {
    schema_version: &'a str,
    file_name: &'a str,
    language: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_seconds: Option<f64>,
    status: &'a str,
    source: &'a SourceMetadata,
    processing: &'a ProcessingMetadata,
    segments: &'a [SentenceRecord],
    words: &'a [WordRecord],
    validation: &'a ValidationSummary,
    warnings: &'a [WarningRecord],
}

/// Writes the 3 synchronized DMM `schema 1.0` package files (UTF-8 **without BOM**):
///
/// 1. `<stem>_veri.json` — backward-compatible summary/raw JSON
/// 2. `<stem>_veri_timing.json` — strict `DMM_TIMING_CONTRACT.md` `schema_version: "1.0"` JSON
/// 3. `<stem>_veri_words.csv` — synchronized 6-column word table matching JSON row-for-row
pub fn write_dmm_package(doc: &DmmDocument, output_stem: &Path) -> Result<Vec<PathBuf>> {
    util::validate_output_stem(output_stem)?;
    let prepared = util::prepare_document(doc)?;
    write_prepared_dmm_package(&prepared, output_stem)
}

pub(crate) fn write_prepared_dmm_package(
    doc: &DmmDocument,
    output_stem: &Path,
) -> Result<Vec<PathBuf>> {
    let veri_json_path = util::stem_with_suffix(output_stem, "_veri.json");
    let timing_json_path = util::stem_with_suffix(output_stem, "_veri_timing.json");
    let words_csv_path = util::stem_with_suffix(output_stem, "_veri_words.csv");

    let safe_name = util::safe_file_name(&doc.source.file_name);
    let veri_payload = LegacyVeriJson {
        schema_version: &doc.schema_version,
        file_name: &safe_name,
        language: &doc.source.language,
        duration_seconds: doc.source.duration_seconds,
        status: &doc.status,
        source: &doc.source,
        processing: &doc.processing,
        segments: &doc.sentences,
        words: &doc.words,
        validation: &doc.validation,
        warnings: &doc.warnings,
    };

    let mut veri_json = serde_json::to_string_pretty(&veri_payload)
        .map_err(|e| WhixpiError::Serialization(format!("failed to serialize _veri.json: {e}")))?;
    veri_json.push('\n');

    let mut timing_json = serde_json::to_string_pretty(doc).map_err(|e| {
        WhixpiError::Serialization(format!("failed to serialize _veri_timing.json: {e}"))
    })?;
    timing_json.push('\n');

    let csv_bytes = build_words_csv_bytes(&doc.words)?;

    util::write_utf8_no_bom(&veri_json_path, &veri_json)?;
    util::write_utf8_no_bom(&timing_json_path, &timing_json)?;
    let csv_text = std::str::from_utf8(&csv_bytes)
        .map_err(|e| WhixpiError::Export(format!("generated CSV was not valid UTF-8: {e}")))?;
    util::write_utf8_no_bom(&words_csv_path, csv_text)?;

    Ok(vec![veri_json_path, timing_json_path, words_csv_path])
}

fn build_words_csv_bytes(words: &[WordRecord]) -> Result<Vec<u8>> {
    let mut writer = csv::WriterBuilder::new()
        .has_headers(true)
        .from_writer(Vec::new());

    writer
        .write_record(CSV_HEADERS)
        .map_err(|e| WhixpiError::Export(format!("failed to write CSV header: {e}")))?;

    for word in words {
        let id = word.id.to_string();
        let start = util::format_opt_f64(word.start);
        let end = util::format_opt_f64(word.end);
        let score = util::format_opt_f64(word.alignment_score);
        let status = word.timing_status.as_str();

        writer
            .write_record([
                id.as_str(),
                word.word.as_str(),
                &start,
                &end,
                &score,
                status,
            ])
            .map_err(|e| WhixpiError::Export(format!("failed to write CSV word row: {e}")))?;
    }

    writer
        .flush()
        .map_err(|e| WhixpiError::Export(format!("failed to flush CSV writer: {e}")))?;

    writer
        .into_inner()
        .map_err(|e| WhixpiError::Export(format!("failed to finalize CSV buffer: {e}")))
}

#[cfg(test)]
mod f1_privacy_tests {
    use std::collections::BTreeMap;

    use whixpi_core::{
        DmmDocument, OutputFormat, ProcessingMetadata, SourceMetadata, ValidationSummary,
        WordRecord,
    };

    use crate::export_all;

    #[test]
    fn exports_strip_full_local_path_from_source_file_name()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let stem = dir.path().join("privacy_check");
        let mut doc = DmmDocument {
            schema_version: "1.0".to_string(),
            source: SourceMetadata {
                file_name: r"C:\Users\SecretPerson\PrivateFolder\demo.mp4".to_string(),
                language: "tr".to_string(),
                duration_seconds: Some(2.0),
            },
            status: "success".to_string(),
            warnings: Vec::new(),
            stages: BTreeMap::new(),
            processing: ProcessingMetadata {
                language: "tr".to_string(),
                model_name: "test-model".to_string(),
                content_mode: "video".to_string(),
                vram_profile: Some("auto".to_string()),
                bridge_ms: 100,
                word_bridge_ms: 50,
                max_lines: "2".to_string(),
                max_words: "0".to_string(),
                base_limit: 75,
                alignment_engine: "none".to_string(),
                device: "cpu".to_string(),
                cuda_available: false,
                compute_type: None,
                gpu_name: None,
                ffmpeg_source: "symphonia_native".to_string(),
                ffmpeg_executable: "symphonia_native".to_string(),
            },
            sentences: Vec::new(),
            words: vec![WordRecord::from_raw(
                1,
                "Merhaba".to_string(),
                Some(0.0),
                Some(0.5),
                Some(0.9),
            )],
            validation: ValidationSummary::default(),
        };
        doc.validate_and_finalize()?;

        let written = export_all(
            &doc,
            &[
                OutputFormat::DmmPackage,
                OutputFormat::Markdown,
                OutputFormat::Docx,
                OutputFormat::Odt,
            ],
            &stem,
        )?;
        assert_eq!(written.len(), 6);

        for path in &written {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if ext == "docx" || ext == "odt" {
                let file = std::fs::File::open(path)?;
                let mut archive = zip::ZipArchive::new(file)?;
                for idx in 0..archive.len() {
                    let mut entry = archive.by_index(idx)?;
                    let mut text = String::new();
                    let _ = std::io::Read::read_to_string(&mut entry, &mut text);
                    assert!(!text.contains("SecretPerson"), "path leaked in {path:?}");
                    assert!(!text.contains("PrivateFolder"), "path leaked in {path:?}");
                }
            } else {
                let text = std::fs::read_to_string(path)?;
                assert!(!text.contains("SecretPerson"), "path leaked in {path:?}");
                assert!(!text.contains("PrivateFolder"), "path leaked in {path:?}");
                if ext == "md" || ext == "json" {
                    assert!(text.contains("demo.mp4"), "expected basename in {path:?}");
                }
            }
        }
        Ok(())
    }
}
