mod cli;
mod live_engine;
mod mcp;
mod pipeline;
mod setup_ai;

use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use whixpi_core::{Result, TimingOverrides, WhixpiError};
use whixpi_models::ModelManager;
use whixpi_platform::{
    AppPaths, app_data_dirs, harden_process_startup, load_app_config, load_security_config,
};

use crate::cli::{Cli, Command, ConfigCommand, ModelsCommand, parse_output_formats};
use crate::live_engine::{auto_select_engine_checked, resolve_effective_models_dir};
use crate::pipeline::{
    TranscribeRequest, build_doctor_report, build_schema_json, get_app_config_value,
    load_glossary_file, load_timing_doc, model_status_view, new_job_id, parse_range,
    query_timing_doc, reexport_timing_doc, run_transcribe_pipeline, serve_ipc_stdio,
    set_app_config_key,
};

fn exit_code_from_err(err: &WhixpiError) -> ExitCode {
    let raw = err.exit_code();
    let byte = u8::try_from(raw).unwrap_or(5);
    ExitCode::from(byte)
}

fn print_json(value: &serde_json::Value) -> Result<()> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| WhixpiError::Serialization(format!("failed to serialize output: {e}")))?;
    println!("{text}");
    Ok(())
}

fn print_json_err(err: &WhixpiError) {
    let msg = whixpi_log::sanitize_line(&err.to_string());
    let payload = serde_json::json!({
        "error": msg,
        "exit_code": err.exit_code()
    });
    println!("{payload}");
}

async fn run(cli: Cli, paths: &AppPaths) -> Result<bool> {
    match cli.command {
        Command::Transcribe(args) => {
            let cfg = load_app_config(paths).unwrap_or_default();
            let sec = load_security_config(paths).unwrap_or_default();
            let mut engine =
                auto_select_engine_checked(paths, &cfg, &sec, args.model.as_deref(), true)?;
            let mode = args.mode.unwrap_or(cfg.default_mode);
            let formats = parse_output_formats(&args.formats, &cfg.default_formats)?;
            let mut glossary = cfg.glossary;
            if let Some(ref g_path) = args.glossary {
                glossary.extend(load_glossary_file(g_path)?);
            }
            let out_dir = args
                .out_dir
                .or_else(|| cfg.output_dir_override.map(PathBuf::from));
            let timing_overrides = TimingOverrides {
                bridge_ms: args.bridge_ms,
                word_bridge_ms: args.word_bridge_ms,
                base_limit: args.base_limit,
                max_lines: args.max_lines,
                max_words: args.max_words,
            };

            let req = TranscribeRequest {
                job_id: new_job_id(),
                input_path: args.input,
                output_dir: out_dir,
                mode,
                language: args.lang.into_language_code(),
                formats,
                glossary,
                timing_overrides,
                model_id: args.model,
            };
            let jsonl_mode = args.jsonl;
            let result = run_transcribe_pipeline(&req, engine.as_mut(), None, |event| {
                if jsonl_mode && let Ok(line) = serde_json::to_string(&event) {
                    let mut out = io::stdout();
                    let _ = writeln!(out, "{line}");
                    let _ = out.flush();
                }
            })?;

            if args.jsonl {
                // Events were already streamed as JSON Lines.
            } else if args.json || args.summary_only {
                let value = if args.summary_only {
                    serde_json::to_value(&result.summary)
                } else {
                    serde_json::to_value(&result)
                }
                .map_err(|e| WhixpiError::Serialization(format!("serialization failed: {e}")))?;
                print_json(&value)?;
            } else {
                println!(
                    "status={} mode={} words={} sentences={} warnings={} files={}",
                    result.summary.status,
                    result.summary.mode,
                    result.summary.word_count,
                    result.summary.sentence_count,
                    result.summary.warning_count,
                    result.summary.output_files.len()
                );
            }
            Ok(args.json || args.jsonl)
        }
        Command::Probe(args) => {
            let probe = whixpi_audio::probe_media(&args.input)?;
            if args.json {
                let val = serde_json::to_value(&probe).map_err(|e| {
                    WhixpiError::Serialization(format!("serialization failed: {e}"))
                })?;
                print_json(&val)?;
            } else {
                println!(
                    "container={} codec={} sample_rate={} channels={} duration={:?} backend={}",
                    probe.container,
                    probe.codec,
                    probe.sample_rate,
                    probe.channels,
                    probe.duration_seconds,
                    probe.decoder_backend
                );
            }
            Ok(args.json)
        }
        Command::Query(args) => {
            let doc = load_timing_doc(&args.timing_json)?;
            let range = match args.range {
                Some(ref r) => Some(parse_range(r)?),
                None => None,
            };
            let result = query_timing_doc(
                &doc,
                args.search.as_deref(),
                args.low_confidence,
                range,
                args.limit,
            )?;
            if args.json {
                let val = serde_json::to_value(&result).map_err(|e| {
                    WhixpiError::Serialization(format!("serialization failed: {e}"))
                })?;
                print_json(&val)?;
            } else {
                println!(
                    "matched_words={}/{} matched_sentences={}/{} truncated={}",
                    result.total_matching_words,
                    result.total_words,
                    result.total_matching_sentences,
                    result.total_sentences,
                    result.truncated
                );
                for w in &result.words {
                    println!(
                        "#{id} [{start:?}..{end:?}] score={score:?} {word}",
                        id = w.id,
                        start = w.start,
                        end = w.end,
                        score = w.alignment_score,
                        word = w.word
                    );
                }
            }
            Ok(args.json)
        }
        Command::Reexport(args) => {
            let formats = parse_output_formats(&args.formats, &[])?;
            let result = reexport_timing_doc(
                &args.timing_json,
                &args.edits,
                &formats,
                args.out_dir.as_deref(),
            )?;
            if args.json {
                let val = serde_json::to_value(&result).map_err(|e| {
                    WhixpiError::Serialization(format!("serialization failed: {e}"))
                })?;
                print_json(&val)?;
            } else {
                println!(
                    "status={} applied_edits={} files={}",
                    result.status,
                    result.applied_edits,
                    result.output_files.len()
                );
            }
            Ok(args.json)
        }
        Command::Doctor(args) => {
            let cfg = load_app_config(paths).unwrap_or_default();
            let sec = load_security_config(paths).unwrap_or_default();
            let report = build_doctor_report(paths, &cfg, &sec);
            if args.json {
                let val = serde_json::to_value(&report).map_err(|e| {
                    WhixpiError::Serialization(format!("serialization failed: {e}"))
                })?;
                print_json(&val)?;
            } else {
                println!(
                    "whixpi={} os={} cpu_cores={} ram_mb={} vram_mb={}/{} ffmpeg={} portable={} mcp_enabled={}",
                    report.version,
                    report.hardware.os_version,
                    report.hardware.cpu_cores,
                    report.hardware.total_ram_mb,
                    report.hardware.free_vram_mb,
                    report.hardware.total_vram_mb,
                    report.ffmpeg_source,
                    report.portable_mode,
                    report.security.mcp_enabled
                );
            }
            Ok(args.json)
        }
        Command::Models(args) => {
            let cfg = load_app_config(paths)?;
            let manager = ModelManager::new(
                resolve_effective_models_dir(paths, &cfg),
                cfg.hf_endpoint_override,
            );
            match args.command {
                ModelsCommand::List { json } => {
                    let items: Vec<_> = manager
                        .list_status()
                        .iter()
                        .map(model_status_view)
                        .collect();
                    if json {
                        let val = serde_json::to_value(&items).map_err(|e| {
                            WhixpiError::Serialization(format!("serialization failed: {e}"))
                        })?;
                        print_json(&val)?;
                    } else {
                        for m in &items {
                            println!(
                                "{} [{}] {} installed={} verified={} bytes={}",
                                m.id, m.badge, m.license_id, m.installed, m.verified, m.total_bytes
                            );
                        }
                    }
                    Ok(json)
                }
                ModelsCommand::Verify { id, json } => {
                    let verified = manager.verify_model(&id)?;
                    if json {
                        print_json(&serde_json::json!({ "model_id": id, "verified": verified }))?;
                    } else {
                        println!("{id}: verified={verified}");
                    }
                    Ok(json)
                }
                ModelsCommand::Download {
                    id,
                    accept_license,
                    json,
                } => {
                    let path = manager
                        .download_model(&id, accept_license.as_deref())
                        .await?;
                    if json {
                        print_json(&serde_json::json!({
                            "model_id": id,
                            "installed": true,
                            "path": whixpi_log::sanitize_line(&path.to_string_lossy())
                        }))?;
                    } else {
                        println!("{id}: installed=true");
                    }
                    Ok(json)
                }
                ModelsCommand::Remove { id, json } => {
                    manager.remove_model(&id)?;
                    if json {
                        print_json(&serde_json::json!({ "model_id": id, "removed": true }))?;
                    } else {
                        println!("{id}: removed=true");
                    }
                    Ok(json)
                }
            }
        }
        Command::Config(args) => match args.command {
            ConfigCommand::Get { key, json } => {
                let cfg = load_app_config(paths)?;
                let value = get_app_config_value(&cfg, key.as_deref())?;
                if json || key.is_none() {
                    print_json(&value)?;
                } else {
                    println!("{value}");
                }
                Ok(json)
            }
            ConfigCommand::Set { key, value, json } => {
                let mut cfg = load_app_config(paths)?;
                set_app_config_key(paths, &mut cfg, &key, &value, false)?;
                if json {
                    print_json(&serde_json::json!({ "updated": true, "key": key }))?;
                } else {
                    println!("updated {key}");
                }
                Ok(json)
            }
        },
        Command::Schema(_args) => {
            print_json(&build_schema_json())?;
            Ok(true)
        }
        Command::SetupAi(args) => {
            let exe_path = args
                .exe_path
                .or_else(|| std::env::current_exe().ok())
                .unwrap_or_else(|| PathBuf::from("whixpi"));
            if let Some(client) = args.print_mcp {
                println!("{}", setup_ai::render_mcp_config(client, &exe_path));
            } else if let Some(lang) = args.print_prompt {
                println!("{}", setup_ai::render_setup_prompt(lang, &exe_path));
            } else if args.print_skill {
                if setup_ai::CANONICAL_SKILL_MD.ends_with('\n') {
                    print!("{}", setup_ai::CANONICAL_SKILL_MD);
                } else {
                    println!("{}", setup_ai::CANONICAL_SKILL_MD);
                }
            } else if let Some(dest) = args.export_skill {
                let written = setup_ai::export_skill(&dest)?;
                println!("exported SKILL.md to {}", written.to_string_lossy());
            }
            Ok(false)
        }
        Command::ServeIpc => {
            serve_ipc_stdio(paths)?;
            Ok(false)
        }
        Command::Mcp => {
            mcp::run_mcp_stdio(paths.clone()).await?;
            Ok(false)
        }
    }
}

fn wants_json_errors(cli: &Cli) -> bool {
    match &cli.command {
        Command::Transcribe(a) => a.json || a.jsonl,
        Command::Probe(a) => a.json,
        Command::Query(a) => a.json,
        Command::Reexport(a) => a.json,
        Command::Doctor(a) => a.json,
        Command::Schema(_) => true,
        Command::Models(m) => match &m.command {
            ModelsCommand::List { json }
            | ModelsCommand::Verify { json, .. }
            | ModelsCommand::Download { json, .. }
            | ModelsCommand::Remove { json, .. } => *json,
        },
        Command::Config(c) => match &c.command {
            ConfigCommand::Get { json, .. } | ConfigCommand::Set { json, .. } => *json,
        },
        Command::SetupAi(_) | Command::ServeIpc | Command::Mcp => false,
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    if let Err(err) = harden_process_startup() {
        eprintln!("{}", whixpi_log::sanitize_line(&err.to_string()));
        return exit_code_from_err(&err);
    }

    let cli = Cli::parse();
    let json_errors = wants_json_errors(&cli);

    let paths = match app_data_dirs() {
        Ok(p) => p,
        Err(err) => {
            if json_errors {
                print_json_err(&err);
            } else {
                eprintln!("{}", whixpi_log::sanitize_line(&err.to_string()));
            }
            return exit_code_from_err(&err);
        }
    };

    let cfg = load_app_config(&paths).unwrap_or_default();
    if let Err(err) = whixpi_log::init_logging(&paths.logs_dir, cfg.log_level) {
        eprintln!(
            "logging init warning: {}",
            whixpi_log::sanitize_line(&err.to_string())
        );
    }

    match run(cli, &paths).await {
        Ok(_) => ExitCode::SUCCESS,
        Err(err) => {
            if json_errors {
                print_json_err(&err);
            } else {
                eprintln!("{}", whixpi_log::sanitize_line(&err.to_string()));
            }
            exit_code_from_err(&err)
        }
    }
}
