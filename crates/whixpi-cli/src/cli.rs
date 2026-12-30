use std::path::PathBuf;

use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};
use whixpi_core::{ContentMode, LanguageCode, OutputFormat, Result, WhixpiError};

#[derive(Debug, Parser)]
#[command(
    name = "whixpi",
    version,
    about = "WHIXPI — Local, zero-telemetry Turkish/English transcription engine, CLI, and stdio MCP server"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Transcribe a media file into timing contracts and subtitles.
    Transcribe(TranscribeArgs),
    /// Inspect audio container, codec, sample rate, and channel layout.
    Probe(ProbeArgs),
    /// Query a DMM timing JSON document without loading the entire transcript.
    Query(QueryArgs),
    /// Apply 1-based word edits to a DMM timing JSON document and re-export outputs.
    Reexport(ReexportArgs),
    /// Report hardware, VRAM, FFmpeg source, model integrity, portable mode, and security summary.
    Doctor(DoctorArgs),
    /// Manage pinned, SHA-256-verified models in the local model directory.
    Models(ModelsArgs),
    /// Read or update non-security application settings in config.toml.
    Config(ConfigArgs),
    /// Print DMM schema 1.0, ContentMode presets, and CLI/IPC JSON schemas.
    Schema(SchemaArgs),
    /// Generate MCP config snippets, SKILL.md, or one-shot setup prompts for AI clients.
    SetupAi(SetupAiArgs),
    /// Run the Tauri GUI <-> engine stdin/stdout JSON Lines loop (zero listening ports).
    ServeIpc,
    /// Run the stdio JSON-RPC 2.0 MCP server (zero listening ports).
    Mcp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliLanguage {
    Tr,
    En,
    Auto,
}

impl CliLanguage {
    #[must_use]
    pub const fn into_language_code(self) -> LanguageCode {
        match self {
            Self::Tr => LanguageCode::Tr,
            Self::En => LanguageCode::En,
            Self::Auto => LanguageCode::Auto,
        }
    }
}

/// Parses a language code string (`tr`, `en`, or `auto`).
pub fn parse_language_code(raw: &str) -> Result<LanguageCode> {
    let lowered = raw.trim().to_lowercase().replace('\u{0307}', "");
    match lowered.as_str() {
        "tr" | "turkish" | "türkçe" => Ok(LanguageCode::Tr),
        "en" | "english" => Ok(LanguageCode::En),
        "auto" => Ok(LanguageCode::Auto),
        other => Err(WhixpiError::InvalidInput(format!(
            "unknown language code '{other}' (expected tr, en, or auto)"
        ))),
    }
}

#[derive(Debug, Args)]
pub struct TranscribeArgs {
    /// Path to input audio or video file.
    pub input: PathBuf,
    /// Content mode: video, film, music, or podcast (defaults to config.toml default_mode).
    #[arg(long)]
    pub mode: Option<ContentMode>,
    /// Transcription language: tr, en, or auto.
    #[arg(long, value_enum, default_value_t = CliLanguage::Tr)]
    pub lang: CliLanguage,
    /// Optional explicit ASR model ID (e.g. qitv-asr-tr-parakeet, bitig-large-v1.0-q5_0, nizarcan-parakeet-tr-en-0.6b).
    #[arg(long)]
    pub model: Option<String>,
    /// Override sentence bridge gap in milliseconds (0 disables bridging; clamped to 0..=5000).
    #[arg(long = "bridge-ms")]
    pub bridge_ms: Option<u64>,
    /// Override word bridge gap in milliseconds (0 disables bridging; clamped to 0..=5000).
    #[arg(long = "word-bridge-ms")]
    pub word_bridge_ms: Option<u64>,
    /// Override base character limit per subtitle cue (clamped to 10..=2000).
    #[arg(long = "base-limit")]
    pub base_limit: Option<usize>,
    /// Override max lines per cue (0 = unlimited/RAW, 1 = Reels single-line, 2 = Netflix 2-line).
    #[arg(long = "max-lines")]
    pub max_lines: Option<usize>,
    /// Override max words per cue (0 = unlimited).
    #[arg(long = "max-words")]
    pub max_words: Option<usize>,
    /// Comma-separated output formats (e.g. dmm_package,sentence_srt,word_srt,plain_txt,markdown).
    #[arg(long, value_delimiter = ',')]
    pub formats: Vec<String>,
    /// Output directory (defaults to config override or input file parent directory).
    #[arg(long = "out-dir")]
    pub out_dir: Option<PathBuf>,
    /// Optional glossary file (JSON array of GlossaryEntry or wrong=correct lines).
    #[arg(long)]
    pub glossary: Option<PathBuf>,
    /// Emit final JSON object on stdout.
    #[arg(long, conflicts_with = "jsonl")]
    pub json: bool,
    /// Stream EngineEvent JSON Lines on stdout.
    #[arg(long, conflicts_with = "json")]
    pub jsonl: bool,
    /// Return compact summary counts/paths only (context-friendly for AI agents).
    #[arg(long = "summary-only")]
    pub summary_only: bool,
}

#[derive(Debug, Args)]
pub struct ProbeArgs {
    /// Path to media file.
    pub input: PathBuf,
    /// Emit JSON output.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct QueryArgs {
    /// Path to *_veri_timing.json document.
    pub timing_json: PathBuf,
    /// Case-insensitive (Turkish-aware) substring search term.
    #[arg(long)]
    pub search: Option<String>,
    /// Filter words with alignment_score strictly below this threshold (0.0..=1.0).
    #[arg(long = "low-confidence")]
    pub low_confidence: Option<f64>,
    /// Time window slice in seconds as start:end (e.g. 12.5:48.0).
    #[arg(long)]
    pub range: Option<String>,
    /// Maximum matched words/sentences returned (context protection).
    #[arg(long, default_value_t = 200)]
    pub limit: usize,
    /// Emit JSON output.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ReexportArgs {
    /// Path to *_veri_timing.json document.
    pub timing_json: PathBuf,
    /// Path to JSON file containing an array of WordEdit entries.
    #[arg(long)]
    pub edits: PathBuf,
    /// Comma-separated output formats to regenerate.
    #[arg(long, value_delimiter = ',', required = true)]
    pub formats: Vec<String>,
    /// Output directory (defaults to timing JSON parent directory).
    #[arg(long = "out-dir")]
    pub out_dir: Option<PathBuf>,
    /// Emit JSON output.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct DoctorArgs {
    /// Emit JSON output.
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ModelsArgs {
    #[command(subcommand)]
    pub command: ModelsCommand,
}

#[derive(Debug, Subcommand)]
pub enum ModelsCommand {
    /// List catalog models with installation, verification, and license badge status.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Verify SHA-256 checksums of an installed model.
    Verify {
        id: String,
        #[arg(long)]
        json: bool,
    },
    /// Download a pinned catalog model (yellow-badge licenses require --accept-license).
    Download {
        id: String,
        #[arg(long = "accept-license")]
        accept_license: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Remove an installed model from the local models directory.
    Remove {
        id: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub command: ConfigCommand,
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Read all app configuration values or a single key.
    Get {
        key: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Update a non-security configuration key (security.toml keys are strictly blocked).
    Set {
        key: String,
        value: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
pub struct SchemaArgs {
    /// Emit JSON output (default output is JSON schema).
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum AiClient {
    Antigravity,
    #[value(alias = "claude_desktop")]
    ClaudeDesktop,
    #[value(alias = "claude_code")]
    ClaudeCode,
    Cursor,
    Codex,
    Vscode,
    #[value(alias = "gemini_cli")]
    GeminiCli,
    Generic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PromptLang {
    Tr,
    En,
}

#[derive(Debug, Args)]
#[command(group(
    ArgGroup::new("action")
        .required(true)
        .multiple(false)
        .args(["print_mcp", "export_skill", "print_prompt", "print_skill"])
))]
pub struct SetupAiArgs {
    /// Print ready-to-paste MCP configuration for the specified AI client.
    #[arg(long = "print-mcp", value_enum)]
    pub print_mcp: Option<AiClient>,
    /// Export the embedded agentskills.io SKILL.md to a file or directory.
    #[arg(long = "export-skill")]
    pub export_skill: Option<PathBuf>,
    /// Print a one-shot AI setup prompt in Turkish or English.
    #[arg(long = "print-prompt", value_enum)]
    pub print_prompt: Option<PromptLang>,
    /// Print the canonical embedded agentskills.io SKILL.md to stdout.
    #[arg(long = "print-skill")]
    pub print_skill: bool,
    /// Optional explicit executable path override (defaults to current whixpi binary path).
    #[arg(long = "exe-path")]
    pub exe_path: Option<PathBuf>,
}

/// Parses a single output format token (canonical snake_case or common CLI alias).
pub fn parse_output_format(raw: &str) -> Result<OutputFormat> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "dmm_package" | "dmm" | "package" | "veri" => Ok(OutputFormat::DmmPackage),
        "sentence_srt" | "srt" | "sentence" => Ok(OutputFormat::SentenceSrt),
        "word_srt" | "word" | "words" => Ok(OutputFormat::WordSrt),
        "plain_txt" | "txt" | "plain" => Ok(OutputFormat::PlainTxt),
        "timed_txt" | "timed" => Ok(OutputFormat::TimedTxt),
        "vtt" | "webvtt" => Ok(OutputFormat::Vtt),
        "ass_karaoke" | "ass" | "karaoke" => Ok(OutputFormat::AssKaraoke),
        "lrc" | "enhanced_lrc" => Ok(OutputFormat::Lrc),
        "markdown" | "md" => Ok(OutputFormat::Markdown),
        "docx" => Ok(OutputFormat::Docx),
        "odt" => Ok(OutputFormat::Odt),
        other => Err(WhixpiError::UnsupportedFormat(format!(
            "unknown output format '{other}'"
        ))),
    }
}

/// Parses a list of output format tokens; falls back to `default_formats` when empty.
pub fn parse_output_formats(
    raw_list: &[String],
    defaults: &[OutputFormat],
) -> Result<Vec<OutputFormat>> {
    if raw_list.is_empty() {
        return Ok(defaults.to_vec());
    }
    let mut parsed = Vec::with_capacity(raw_list.len());
    for item in raw_list {
        for part in item.split(',') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            let fmt = parse_output_format(trimmed)?;
            if !parsed.contains(&fmt) {
                parsed.push(fmt);
            }
        }
    }
    if parsed.is_empty() {
        return Err(WhixpiError::InvalidInput(
            "at least one valid output format is required".to_string(),
        ));
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_formats_and_aliases() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let parsed = parse_output_formats(
            &[
                "dmm".into(),
                "srt".into(),
                "md".into(),
                "sentence_srt".into(),
            ],
            &[],
        )?;
        assert_eq!(
            parsed,
            vec![
                OutputFormat::DmmPackage,
                OutputFormat::SentenceSrt,
                OutputFormat::Markdown,
            ]
        );
        Ok(())
    }

    #[test]
    fn rejects_unknown_format() {
        let res = parse_output_format("pdf_magic");
        assert!(matches!(res, Err(WhixpiError::UnsupportedFormat(_))));
    }

    #[test]
    fn clap_parses_all_key_subcommands() -> std::result::Result<(), Box<dyn std::error::Error>> {
        let cli = Cli::try_parse_from([
            "whixpi",
            "transcribe",
            "sample.mp4",
            "--mode",
            "podcast",
            "--formats",
            "dmm_package,markdown",
            "--jsonl",
            "--summary-only",
        ])?;
        assert!(matches!(cli.command, Command::Transcribe(_)));

        let setup = Cli::try_parse_from(["whixpi", "setup-ai", "--print-mcp", "codex"])?;
        assert!(matches!(setup.command, Command::SetupAi(_)));

        let mcp = Cli::try_parse_from(["whixpi", "mcp"])?;
        assert!(matches!(mcp.command, Command::Mcp));

        let ipc = Cli::try_parse_from(["whixpi", "serve-ipc"])?;
        assert!(matches!(ipc.command, Command::ServeIpc));
        Ok(())
    }

    #[test]
    fn clap_parses_lang_model_and_timing_override_flags()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let default_cli = Cli::try_parse_from(["whixpi", "transcribe", "a.wav"])?;
        let Command::Transcribe(def_args) = default_cli.command else {
            return Err("expected Transcribe".into());
        };
        assert_eq!(def_args.lang, CliLanguage::Tr);
        assert_eq!(def_args.lang.into_language_code(), LanguageCode::Tr);
        assert!(def_args.model.is_none());
        assert!(def_args.max_lines.is_none());
        assert!(def_args.max_words.is_none());

        let custom_cli = Cli::try_parse_from([
            "whixpi",
            "transcribe",
            "clip.mp4",
            "--lang",
            "en",
            "--model",
            "bitig-large-v1.0-q5_0",
            "--bridge-ms",
            "120",
            "--word-bridge-ms",
            "40",
            "--base-limit",
            "42",
            "--max-lines",
            "1",
            "--max-words",
            "5",
        ])?;
        let Command::Transcribe(args) = custom_cli.command else {
            return Err("expected Transcribe".into());
        };
        assert_eq!(args.lang.into_language_code(), LanguageCode::En);
        assert_eq!(args.model.as_deref(), Some("bitig-large-v1.0-q5_0"));
        assert_eq!(args.bridge_ms, Some(120));
        assert_eq!(args.word_bridge_ms, Some(40));
        assert_eq!(args.base_limit, Some(42));
        assert_eq!(args.max_lines, Some(1));
        assert_eq!(args.max_words, Some(5));

        let auto_cli = Cli::try_parse_from(["whixpi", "transcribe", "clip.mp4", "--lang", "auto"])?;
        let Command::Transcribe(auto_args) = auto_cli.command else {
            return Err("expected Transcribe".into());
        };
        assert_eq!(auto_args.lang.into_language_code(), LanguageCode::Auto);
        assert_eq!(parse_language_code("TR")?, LanguageCode::Tr);
        assert_eq!(parse_language_code("Türkçe")?, LanguageCode::Tr);
        assert_eq!(parse_language_code("TÜRKÇE")?, LanguageCode::Tr);
        assert_eq!(parse_language_code("en")?, LanguageCode::En);
        assert_eq!(parse_language_code("ENGLISH")?, LanguageCode::En);
        assert_eq!(parse_language_code("auto")?, LanguageCode::Auto);
        assert!(matches!(
            parse_language_code("de"),
            Err(WhixpiError::InvalidInput(_))
        ));
        Ok(())
    }

    #[test]
    fn clap_parses_setup_ai_print_skill_and_underscore_aliases()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let skill_cli = Cli::try_parse_from(["whixpi", "setup-ai", "--print-skill"])?;
        let Command::SetupAi(skill_args) = skill_cli.command else {
            return Err("expected SetupAi".into());
        };
        assert!(skill_args.print_skill);
        assert!(skill_args.print_mcp.is_none());

        for (raw, expected) in [
            ("claude_desktop", AiClient::ClaudeDesktop),
            ("claude_code", AiClient::ClaudeCode),
            ("gemini_cli", AiClient::GeminiCli),
        ] {
            let parsed = Cli::try_parse_from(["whixpi", "setup-ai", "--print-mcp", raw])?;
            let Command::SetupAi(args) = parsed.command else {
                return Err("expected SetupAi".into());
            };
            assert_eq!(args.print_mcp, Some(expected));
        }

        assert!(
            Cli::try_parse_from([
                "whixpi",
                "setup-ai",
                "--print-skill",
                "--print-mcp",
                "codex"
            ])
            .is_err()
        );
        Ok(())
    }
}
