//! DMM timing contract (`schema 1.0`) package writer and multi-format exporters.
//!
//! All text outputs are written atomically as UTF-8 **without BOM**.

mod dmm;
mod office;
mod paragraphs;
mod subtitles;
mod util;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use whixpi_core::{DmmDocument, Exporter, OutputFormat, Result, WordRecord};

pub use dmm::write_dmm_package;

/// Exports `doc` into all requested `formats` at `output_stem`.
///
/// Duplicate entries in `formats` are deduplicated while preserving first-seen order.
/// Returns the ordered list of written file paths.
pub fn export_all(
    doc: &DmmDocument,
    formats: &[OutputFormat],
    output_stem: &Path,
) -> Result<Vec<PathBuf>> {
    export_all_with_word_srt(doc, None, formats, output_stem)
}

/// Exports `doc` into all requested `formats` at `output_stem`, optionally using an
/// isolated word list (`word_srt_override`, e.g. Chronos 2.0 + Word Bridge branch)
/// solely for [`OutputFormat::WordSrt`].
///
/// [`OutputFormat::DmmPackage`] (`_veri.json`, `_veri_timing.json`, `_veri_words.csv`)
/// always writes raw `doc.words` untouched.
pub fn export_all_with_word_srt(
    doc: &DmmDocument,
    word_srt_override: Option<&[WordRecord]>,
    formats: &[OutputFormat],
    output_stem: &Path,
) -> Result<Vec<PathBuf>> {
    util::validate_output_stem(output_stem)?;
    let prepared = util::prepare_document(doc)?;

    let mut seen: Vec<OutputFormat> = Vec::with_capacity(formats.len());
    let mut written: Vec<PathBuf> = Vec::new();

    for &format in formats {
        if seen.contains(&format) {
            continue;
        }
        seen.push(format);
        written.extend(export_prepared(
            &prepared,
            word_srt_override,
            format,
            output_stem,
        )?);
    }

    Ok(written)
}

/// Exports `doc` into a single `format` at `output_stem`.
///
/// Returns the list of written file paths (`3` paths for [`OutputFormat::DmmPackage`],
/// `1` path for every other format).
pub fn export_single(
    doc: &DmmDocument,
    format: OutputFormat,
    output_stem: &Path,
) -> Result<Vec<PathBuf>> {
    util::validate_output_stem(output_stem)?;
    let prepared = util::prepare_document(doc)?;
    export_prepared(&prepared, None, format, output_stem)
}

fn export_prepared(
    doc: &DmmDocument,
    word_srt_override: Option<&[WordRecord]>,
    format: OutputFormat,
    output_stem: &Path,
) -> Result<Vec<PathBuf>> {
    match format {
        OutputFormat::DmmPackage => dmm::write_prepared_dmm_package(doc, output_stem),
        OutputFormat::SentenceSrt => {
            subtitles::write_sentence_srt(doc, output_stem).map(|p| vec![p])
        }
        OutputFormat::WordSrt => {
            let words = word_srt_override.unwrap_or(&doc.words);
            subtitles::write_word_srt_words(words, output_stem).map(|p| vec![p])
        }
        OutputFormat::PlainTxt => subtitles::write_plain_txt(doc, output_stem).map(|p| vec![p]),
        OutputFormat::TimedTxt => subtitles::write_timed_txt(doc, output_stem).map(|p| vec![p]),
        OutputFormat::Vtt => subtitles::write_vtt(doc, output_stem).map(|p| vec![p]),
        OutputFormat::AssKaraoke => subtitles::write_ass_karaoke(doc, output_stem).map(|p| vec![p]),
        OutputFormat::Lrc => subtitles::write_lrc(doc, output_stem).map(|p| vec![p]),
        OutputFormat::Markdown => subtitles::write_markdown(doc, output_stem).map(|p| vec![p]),
        OutputFormat::Docx => office::write_docx(doc, output_stem).map(|p| vec![p]),
        OutputFormat::Odt => office::write_odt(doc, output_stem).map(|p| vec![p]),
    }
}

/// Returns the [`Exporter`] implementation for the requested [`OutputFormat`].
#[must_use]
pub fn exporter_for(format: OutputFormat) -> Box<dyn Exporter> {
    match format {
        OutputFormat::DmmPackage => Box::new(DmmPackageExporter),
        OutputFormat::SentenceSrt => Box::new(SentenceSrtExporter),
        OutputFormat::WordSrt => Box::new(WordSrtExporter),
        OutputFormat::PlainTxt => Box::new(PlainTxtExporter),
        OutputFormat::TimedTxt => Box::new(TimedTxtExporter),
        OutputFormat::Vtt => Box::new(VttExporter),
        OutputFormat::AssKaraoke => Box::new(AssKaraokeExporter),
        OutputFormat::Lrc => Box::new(LrcExporter),
        OutputFormat::Markdown => Box::new(MarkdownExporter),
        OutputFormat::Docx => Box::new(DocxExporter),
        OutputFormat::Odt => Box::new(OdtExporter),
    }
}

macro_rules! impl_exporter {
    ($name:ident, $format:expr, $ext:expr) => {
        #[derive(Debug, Default, Clone, Copy)]
        pub struct $name;

        impl Exporter for $name {
            fn format(&self) -> OutputFormat {
                $format
            }

            fn extension(&self) -> &'static str {
                $ext
            }

            fn export(&self, doc: &DmmDocument, output_stem: &Path) -> Result<Vec<PathBuf>> {
                export_single(doc, $format, output_stem)
            }
        }
    };
}

impl_exporter!(DmmPackageExporter, OutputFormat::DmmPackage, "json");
impl_exporter!(SentenceSrtExporter, OutputFormat::SentenceSrt, "srt");
impl_exporter!(WordSrtExporter, OutputFormat::WordSrt, "srt");
impl_exporter!(PlainTxtExporter, OutputFormat::PlainTxt, "txt");
impl_exporter!(TimedTxtExporter, OutputFormat::TimedTxt, "txt");
impl_exporter!(VttExporter, OutputFormat::Vtt, "vtt");
impl_exporter!(AssKaraokeExporter, OutputFormat::AssKaraoke, "ass");
impl_exporter!(LrcExporter, OutputFormat::Lrc, "lrc");
impl_exporter!(MarkdownExporter, OutputFormat::Markdown, "md");
impl_exporter!(DocxExporter, OutputFormat::Docx, "docx");
impl_exporter!(OdtExporter, OutputFormat::Odt, "odt");
