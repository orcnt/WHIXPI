use std::fmt::Write as _;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};

use whixpi_core::{DmmDocument, Result, WhixpiError};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::paragraphs::{ProseParagraph, group_prose_paragraphs_preserve_tabs};
use crate::util;

const DOCX_CONTENT_TYPES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>
"#;

const DOCX_RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>
"#;

const ODT_MIMETYPE: &[u8] = b"application/vnd.oasis.opendocument.text";

const ODT_MANIFEST_XML: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.2">
  <manifest:file-entry manifest:full-path="/" manifest:version="1.2" manifest:media-type="application/vnd.oasis.opendocument.text"/>
  <manifest:file-entry manifest:full-path="styles.xml" manifest:media-type="text/xml"/>
  <manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/>
</manifest:manifest>
"#;

/// Escapes text for XML 1.0 character data and attributes while removing illegal control chars.
#[must_use]
pub(crate) fn xml_escape(input: &str) -> String {
    let cleaned: String = input
        .chars()
        .filter(|&ch| {
            let is_allowed_ctrl = ch == '\t' || ch == '\n' || ch == '\r';
            (ch >= '\u{20}' || is_allowed_ctrl) && ch != '\u{FFFE}' && ch != '\u{FFFF}'
        })
        .collect();
    quick_xml::escape::escape(cleaned.as_str()).into_owned()
}

/// Writes a minimal, valid OOXML `.docx` file (`<stem>.docx`).
pub(crate) fn write_docx(doc: &DmmDocument, output_stem: &Path) -> Result<PathBuf> {
    let path = util::stem_with_suffix(output_stem, ".docx");
    let document_xml = build_docx_document_xml(doc);

    let mut buffer = Cursor::new(Vec::new());
    {
        let mut archive = ZipWriter::new(&mut buffer);
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        add_zip_entry(
            &mut archive,
            "[Content_Types].xml",
            DOCX_CONTENT_TYPES_XML.as_bytes(),
            deflated,
        )?;
        add_zip_entry(
            &mut archive,
            "_rels/.rels",
            DOCX_RELS_XML.as_bytes(),
            deflated,
        )?;
        add_zip_entry(
            &mut archive,
            "word/document.xml",
            document_xml.as_bytes(),
            deflated,
        )?;

        archive
            .finish()
            .map_err(|e| WhixpiError::Export(format!("failed to finalize DOCX archive: {e}")))?;
    }

    util::write_bytes_atomic(&path, buffer.get_ref())?;
    Ok(path)
}

/// Writes a minimal, valid OpenDocument `.odt` file (`<stem>.odt`).
///
/// Per ODF packaging spec, `mimetype` is written first with [`CompressionMethod::Stored`].
pub(crate) fn write_odt(doc: &DmmDocument, output_stem: &Path) -> Result<PathBuf> {
    let path = util::stem_with_suffix(output_stem, ".odt");
    let styles_xml = build_odt_styles_xml(doc);
    let content_xml = build_odt_content_xml(doc);

    let mut buffer = Cursor::new(Vec::new());
    {
        let mut archive = ZipWriter::new(&mut buffer);
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        add_zip_entry(&mut archive, "mimetype", ODT_MIMETYPE, stored)?;
        add_zip_entry(
            &mut archive,
            "META-INF/manifest.xml",
            ODT_MANIFEST_XML.as_bytes(),
            deflated,
        )?;
        add_zip_entry(&mut archive, "styles.xml", styles_xml.as_bytes(), deflated)?;
        add_zip_entry(
            &mut archive,
            "content.xml",
            content_xml.as_bytes(),
            deflated,
        )?;

        archive
            .finish()
            .map_err(|e| WhixpiError::Export(format!("failed to finalize ODT archive: {e}")))?;
    }

    util::write_bytes_atomic(&path, buffer.get_ref())?;
    Ok(path)
}

fn add_zip_entry(
    archive: &mut ZipWriter<&mut Cursor<Vec<u8>>>,
    name: &str,
    data: &[u8],
    options: SimpleFileOptions,
) -> Result<()> {
    archive
        .start_file(name, options)
        .map_err(|e| WhixpiError::Export(format!("failed to start ZIP entry '{name}': {e}")))?;
    archive
        .write_all(data)
        .map_err(|e| WhixpiError::Export(format!("failed to write ZIP entry '{name}': {e}")))?;
    Ok(())
}

fn build_docx_document_xml(doc: &DmmDocument) -> String {
    let title = util::document_title(doc);
    let meta = format_meta_line(doc);
    let paragraphs = group_prose_paragraphs_preserve_tabs(doc, true);

    let mut xml = String::new();
    xml.push_str(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
"#,
    );

    append_docx_title(&mut xml, &title);
    append_docx_meta(&mut xml, &meta);

    for para in &paragraphs {
        append_docx_prose_paragraph(&mut xml, para);
    }

    xml.push_str("    <w:sectPr/>\n  </w:body>\n</w:document>\n");
    xml
}

fn append_docx_title(xml: &mut String, title: &str) {
    let escaped = xml_escape(title);
    let _ = writeln!(
        xml,
        "    <w:p><w:pPr><w:spacing w:after=\"120\"/></w:pPr><w:r><w:rPr><w:b/><w:sz w:val=\"32\"/></w:rPr><w:t xml:space=\"preserve\">{escaped}</w:t></w:r></w:p>"
    );
}

fn append_docx_meta(xml: &mut String, meta: &str) {
    let escaped = xml_escape(meta);
    let _ = writeln!(
        xml,
        "    <w:p><w:pPr><w:spacing w:after=\"240\"/><w:pBdr><w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"6\" w:color=\"CCCCCC\"/></w:pBdr></w:pPr><w:r><w:rPr><w:color w:val=\"666666\"/><w:sz w:val=\"19\"/></w:rPr><w:t xml:space=\"preserve\">{escaped}</w:t></w:r></w:p>"
    );
}

fn append_docx_prose_paragraph(xml: &mut String, para: &ProseParagraph) {
    let body_escaped = xml_escape(&para.text);
    if let Some(speaker) = para.speaker.as_deref()
        && !speaker.is_empty()
    {
        let spk_escaped = xml_escape(&format!("{speaker}: "));
        let _ = writeln!(
            xml,
            "    <w:p><w:pPr><w:spacing w:after=\"160\" w:line=\"276\" w:lineRule=\"auto\"/></w:pPr><w:r><w:rPr><w:b/><w:sz w:val=\"22\"/></w:rPr><w:t xml:space=\"preserve\">{spk_escaped}</w:t></w:r><w:r><w:rPr><w:sz w:val=\"22\"/></w:rPr><w:t xml:space=\"preserve\">{body_escaped}</w:t></w:r></w:p>"
        );
    } else {
        let _ = writeln!(
            xml,
            "    <w:p><w:pPr><w:spacing w:after=\"160\" w:line=\"276\" w:lineRule=\"auto\"/></w:pPr><w:r><w:rPr><w:sz w:val=\"22\"/></w:rPr><w:t xml:space=\"preserve\">{body_escaped}</w:t></w:r></w:p>"
        );
    }
}

fn odt_language_attrs(language: &str) -> &'static str {
    match language.trim().to_ascii_lowercase().as_str() {
        "tr" => r#" fo:language="tr" fo:country="TR""#,
        "en" => r#" fo:language="en" fo:country="US""#,
        "de" => r#" fo:language="de" fo:country="DE""#,
        "fr" => r#" fo:language="fr" fo:country="FR""#,
        "es" => r#" fo:language="es" fo:country="ES""#,
        _ => "",
    }
}

fn build_odt_styles_xml(doc: &DmmDocument) -> String {
    let lang_attrs = odt_language_attrs(&doc.source.language);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<office:document-styles xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" office:version="1.2">
  <office:styles>
    <style:default-style style:family="paragraph">
      <style:text-properties style:use-window-font-color="true" fo:font-size="11pt"{lang_attrs}/>
    </style:default-style>
    <style:style style:name="Standard" style:family="paragraph" style:class="text">
      <style:text-properties style:use-window-font-color="true" fo:font-size="11pt"{lang_attrs}/>
    </style:style>
  </office:styles>
</office:document-styles>
"#
    )
}

fn build_odt_content_xml(doc: &DmmDocument) -> String {
    let title = util::document_title(doc);
    let meta = format_meta_line(doc);
    let paragraphs = group_prose_paragraphs_preserve_tabs(doc, true);
    let lang_attrs = odt_language_attrs(&doc.source.language);

    let mut xml = String::new();
    let _ = write!(
        xml,
        r##"<?xml version="1.0" encoding="UTF-8"?>
<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" office:version="1.2">
  <office:automatic-styles>
    <style:style style:name="WhixpiTitle" style:family="paragraph" style:parent-style-name="Standard">
      <style:paragraph-properties fo:margin-bottom="0.22cm"/>
      <style:text-properties style:use-window-font-color="true" fo:font-size="16pt" fo:font-weight="bold"{lang_attrs}/>
    </style:style>
    <style:style style:name="WhixpiMeta" style:family="paragraph" style:parent-style-name="Standard">
      <style:paragraph-properties fo:margin-bottom="0.45cm" fo:padding-bottom="0.15cm" fo:border-bottom="0.5pt solid #888888"/>
      <style:text-properties style:use-window-font-color="true" fo:font-size="9.5pt" fo:font-style="italic"{lang_attrs}/>
    </style:style>
    <style:style style:name="WhixpiBody" style:family="paragraph" style:parent-style-name="Standard">
      <style:paragraph-properties fo:margin-bottom="0.30cm" fo:line-height="135%"/>
      <style:text-properties style:use-window-font-color="true" fo:font-size="11pt"{lang_attrs}/>
    </style:style>
    <style:style style:name="WhixpiSpeaker" style:family="text">
      <style:text-properties style:use-window-font-color="true" fo:font-weight="bold"/>
    </style:style>
  </office:automatic-styles>
  <office:body>
    <office:text>
"##,
    );

    let _ = writeln!(
        xml,
        "      <text:h text:style-name=\"WhixpiTitle\" text:outline-level=\"1\">{}</text:h>",
        xml_escape(&title)
    );
    let _ = writeln!(
        xml,
        "      <text:p text:style-name=\"WhixpiMeta\">{}</text:p>",
        xml_escape(&meta)
    );

    for para in &paragraphs {
        let body_escaped = xml_escape(&para.text);
        if let Some(speaker) = para.speaker.as_deref()
            && !speaker.is_empty()
        {
            let spk_escaped = xml_escape(&format!("{speaker}: "));
            let _ = writeln!(
                xml,
                "      <text:p text:style-name=\"WhixpiBody\"><text:span text:style-name=\"WhixpiSpeaker\">{spk_escaped}</text:span>{body_escaped}</text:p>"
            );
        } else {
            let _ = writeln!(
                xml,
                "      <text:p text:style-name=\"WhixpiBody\">{body_escaped}</text:p>"
            );
        }
    }

    xml.push_str("    </office:text>\n  </office:body>\n</office:document-content>\n");
    xml
}

fn format_meta_line(doc: &DmmDocument) -> String {
    format!(
        "Source: {} | Language: {} | Mode: {} | Model: {} | Words: {} | Schema: {}",
        util::safe_file_name(&doc.source.file_name),
        util::sanitize_single_line(&doc.source.language),
        util::sanitize_single_line(&doc.processing.content_mode),
        util::sanitize_single_line(&doc.processing.model_name),
        doc.validation.total_words,
        doc.schema_version,
    )
}
