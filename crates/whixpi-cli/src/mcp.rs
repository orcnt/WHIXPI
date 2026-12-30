use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use whixpi_core::{
    ContentMode, LanguageCode, McpPermission, OutputFormat, Result, TimingOverrides, WhixpiError,
    WordEdit,
};
use whixpi_models::ModelManager;
use whixpi_platform::{AppPaths, load_app_config, load_security_config};
use whixpi_security::updater::{
    ALLOW_DOWNGRADES, OFFICIAL_RELEASE_URL_PREFIX, PINNED_RELEASE_PUBKEY, is_release_pubkey_pinned,
};
use whixpi_security::{AllowedRootsGuard, verify_minisign_bytes};

use crate::cli::{parse_language_code, parse_output_formats};
use crate::live_engine::auto_select_engine_checked;
use crate::pipeline::{
    BoundedLine, MAX_QUERY_LIMIT, MAX_STDIO_LINE_BYTES, TranscribeRequest,
    build_doctor_report_with_policy, build_schema_json, finalize_bounded_line,
    get_app_config_value, model_status_view, new_job_id, parse_range, push_bounded_segment,
    query_timing_doc, resolve_models_dir, run_transcribe_pipeline, set_app_config_key,
};

const MCP_PROTOCOL_VERSION: &str = "2025-03-26";
const MAX_UPDATE_PAYLOAD_BYTES: u64 = 256 * 1024 * 1024;
const MAX_SIGNATURE_BYTES: usize = 16 * 1024;
const MAX_BATCH_INPUTS: usize = 25;

#[derive(Debug, Serialize)]
struct JsonRpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<JsonRpcError>,
}

#[derive(Debug, Serialize)]
struct JsonRpcError {
    code: i64,
    message: String,
}

/// Pure-Rust stdio JSON-RPC 2.0 MCP dispatcher implementing all 6 permission switches,
/// AllowedRootsGuard enforcement, Privilege-Escalation Lock, and Ed25519/Minisign update gate.
/// Designed to slot directly behind `rmcp::ServerHandler` once `rmcp 3.17.1` sources are cached.
pub struct McpDispatcher {
    paths: AppPaths,
    /// Test-only override for verifying Minisign signature flow; `None` enforces `PINNED_RELEASE_PUBKEY`.
    #[cfg(test)]
    trusted_pubkey_override: Option<String>,
}

impl McpDispatcher {
    #[must_use]
    pub fn new(paths: AppPaths) -> Self {
        Self {
            paths,
            #[cfg(test)]
            trusted_pubkey_override: None,
        }
    }

    fn trusted_release_pubkey(&self) -> &str {
        #[cfg(test)]
        if let Some(ref key) = self.trusted_pubkey_override {
            return key.as_str();
        }
        PINNED_RELEASE_PUBKEY
    }

    /// Dispatches a single JSON-RPC 2.0 line. Returns `None` for notifications.
    pub async fn dispatch_json_rpc_line(&self, line: &str) -> Option<String> {
        let raw_value: Value = match serde_json::from_str(line.trim()) {
            Ok(v) => v,
            Err(err) => {
                let resp = JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32700,
                        message: whixpi_log::sanitize_line(&format!("parse error: {err}")),
                    }),
                };
                return serde_json::to_string(&resp).ok();
            }
        };

        let Some(obj) = raw_value.as_object() else {
            let resp = JsonRpcResponse {
                jsonrpc: "2.0",
                id: Value::Null,
                result: None,
                error: Some(JsonRpcError {
                    code: -32600,
                    message: "invalid request: JSON-RPC request must be a single JSON object (batch arrays are not supported)"
                        .to_string(),
                }),
            };
            return serde_json::to_string(&resp).ok();
        };

        let id_opt = if let Some(raw_id) = obj.get("id") {
            if !matches!(raw_id, Value::Null | Value::Number(_) | Value::String(_)) {
                let resp = JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32600,
                        message: "invalid request: 'id' must be a string, number, or null"
                            .to_string(),
                    }),
                };
                return serde_json::to_string(&resp).ok();
            }
            Some(raw_id.clone())
        } else {
            None
        };

        let reply_id = id_opt.clone().unwrap_or(Value::Null);

        let valid_version = obj
            .get("jsonrpc")
            .and_then(Value::as_str)
            .is_some_and(|v| v == "2.0");
        if !valid_version {
            let resp = JsonRpcResponse {
                jsonrpc: "2.0",
                id: reply_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32600,
                    message: "invalid request: 'jsonrpc' must equal \"2.0\"".to_string(),
                }),
            };
            return serde_json::to_string(&resp).ok();
        }

        let Some(method) = obj
            .get("method")
            .and_then(Value::as_str)
            .filter(|m| !m.is_empty())
        else {
            let resp = JsonRpcResponse {
                jsonrpc: "2.0",
                id: reply_id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32600,
                    message: "invalid request: 'method' must be a non-empty string".to_string(),
                }),
            };
            return serde_json::to_string(&resp).ok();
        };

        // Notifications omit `id` entirely and expect no reply.
        // Requests with `"id": null` carry `Some(Value::Null)` and DO receive a reply.
        let id = id_opt?;

        let params = obj.get("params").cloned().unwrap_or(Value::Null);

        let response = match method {
            "initialize" => JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: Some(json!({
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {
                        "tools": { "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "whixpi",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                })),
                error: None,
            },
            "ping" => JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: Some(json!({})),
                error: None,
            },
            "tools/list" => JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: Some(json!({ "tools": tool_definitions() })),
                error: None,
            },
            "tools/call" => {
                let Some(params_obj) = params.as_object() else {
                    let resp = JsonRpcResponse {
                        jsonrpc: "2.0",
                        id,
                        result: None,
                        error: Some(JsonRpcError {
                            code: -32602,
                            message: "tools/call requires 'params' to be a JSON object".to_string(),
                        }),
                    };
                    return serde_json::to_string(&resp).ok();
                };

                let name = params_obj.get("name").and_then(Value::as_str).unwrap_or("");
                let args = match params_obj.get("arguments") {
                    None | Some(Value::Null) => json!({}),
                    Some(v @ Value::Object(_)) => v.clone(),
                    Some(_) => {
                        let resp = JsonRpcResponse {
                            jsonrpc: "2.0",
                            id,
                            result: None,
                            error: Some(JsonRpcError {
                                code: -32602,
                                message: "tools/call 'arguments' must be a JSON object".to_string(),
                            }),
                        };
                        return serde_json::to_string(&resp).ok();
                    }
                };

                if name.is_empty() {
                    JsonRpcResponse {
                        jsonrpc: "2.0",
                        id,
                        result: None,
                        error: Some(JsonRpcError {
                            code: -32602,
                            message: "tools/call requires non-empty 'name'".to_string(),
                        }),
                    }
                } else {
                    match self.dispatch_tool_call(name, args).await {
                        Ok(value) => {
                            let text = serde_json::to_string_pretty(&value)
                                .unwrap_or_else(|_| "{}".to_string());
                            JsonRpcResponse {
                                jsonrpc: "2.0",
                                id,
                                result: Some(json!({
                                    "content": [{ "type": "text", "text": text }],
                                    "isError": false
                                })),
                                error: None,
                            }
                        }
                        Err(err) => {
                            let sanitized = whixpi_log::sanitize_line(&err.to_string());
                            JsonRpcResponse {
                                jsonrpc: "2.0",
                                id,
                                result: Some(json!({
                                    "content": [{
                                        "type": "text",
                                        "text": json!({
                                            "error": sanitized,
                                            "exit_code": err.exit_code()
                                        }).to_string()
                                    }],
                                    "isError": true
                                })),
                                error: None,
                            }
                        }
                    }
                }
            }
            other => JsonRpcResponse {
                jsonrpc: "2.0",
                id,
                result: None,
                error: Some(JsonRpcError {
                    code: -32601,
                    message: format!("method not found: {other}"),
                }),
            },
        };

        serde_json::to_string(&response).ok()
    }

    /// Executes a named MCP tool after reloading fresh `security.toml` and checking policy gates.
    pub async fn dispatch_tool_call(&self, name: &str, args: Value) -> Result<Value> {
        let sec = load_security_config(&self.paths)?;
        let required_perm = tool_permission(name)?;
        sec.check_permission(required_perm)?;

        match name {
            "whixpi_status" => {
                let cfg = load_app_config(&self.paths)?;
                let hw = whixpi_platform::query_system_info();
                Ok(json!({
                    "version": env!("CARGO_PKG_VERSION"),
                    "portable_mode": self.paths.portable,
                    "default_mode": cfg.default_mode,
                    "free_vram_mb": hw.free_vram_mb,
                    "total_vram_mb": hw.total_vram_mb,
                    "allowed_root_count": sec.allowed_roots.len(),
                    "listening_ports": 0,
                    "telemetry": "disabled"
                }))
            }
            "whixpi_doctor" => {
                let cfg = load_app_config(&self.paths)?;
                let report = sanitize_mcp_doctor_report(build_doctor_report_with_policy(
                    &self.paths,
                    &cfg,
                    &sec,
                    false,
                ));
                to_value(&report)
            }
            "whixpi_probe_media" => {
                let raw_path = required_str(&args, "path")?;
                let guard = AllowedRootsGuard::new(&sec.allowed_roots)?;
                let safe_path = guard.verify_input_path(Path::new(&raw_path))?;
                let probe = whixpi_audio::probe_media(&safe_path)?;
                to_value(&probe)
            }
            "whixpi_models_list" => {
                let cfg = load_app_config(&self.paths)?;
                let manager = ModelManager::new(
                    resolve_models_dir(&self.paths, &cfg),
                    cfg.hf_endpoint_override,
                );
                let items: Vec<_> = manager
                    .list_status()
                    .iter()
                    .map(model_status_view)
                    .collect();
                to_value(&items)
            }
            "whixpi_schema" => Ok(build_schema_json()),
            "whixpi_query_transcript" => {
                let raw_path = required_str(&args, "timing_path")?;
                let guard = AllowedRootsGuard::new(&sec.allowed_roots)?;
                let safe_path = guard.verify_input_path(Path::new(&raw_path))?;
                let doc = crate::pipeline::load_timing_doc(&safe_path)?;
                let search = optional_str(&args, "search")?;
                let low_conf = optional_f64(&args, "low_confidence")?;
                let range = match optional_str(&args, "range")? {
                    Some(r) => Some(parse_range(&r)?),
                    None => None,
                };
                let limit = optional_query_limit(&args)?;
                let result = query_timing_doc(&doc, search.as_deref(), low_conf, range, limit)?;
                to_value(&result)
            }
            "whixpi_diagnostic_summary" => {
                let cfg = load_app_config(&self.paths)?;
                let hw = whixpi_platform::query_system_info();
                let hw_text = format!(
                    "os={} cpu_cores={} ram_mb={} gpu={} vram_mb={}/{}",
                    hw.os_version,
                    hw.cpu_cores,
                    hw.total_ram_mb,
                    hw.gpu_name.as_deref().unwrap_or("none"),
                    hw.free_vram_mb.unwrap_or(0),
                    hw.total_vram_mb.unwrap_or(0)
                );
                let manager = ModelManager::new(
                    resolve_models_dir(&self.paths, &cfg),
                    cfg.hf_endpoint_override,
                );
                let models_summary = manager
                    .list_status()
                    .iter()
                    .map(|m| {
                        format!(
                            "{}(installed={},verified={})",
                            m.id, m.installed, m.verified
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                let bundle = whixpi_log::build_diagnostic_bundle(
                    &self.paths.logs_dir,
                    env!("CARGO_PKG_VERSION"),
                    &hw_text,
                    &models_summary,
                )?;
                Ok(json!({ "diagnostic_bundle": bundle }))
            }
            "whixpi_transcribe" => {
                let cfg = load_app_config(&self.paths)?;
                let guard = AllowedRootsGuard::new(&sec.allowed_roots)?;
                let raw_input = required_str(&args, "input_path")?;
                let safe_input = guard.verify_input_path(Path::new(&raw_input))?;

                let target_out_dir = match optional_str(&args, "output_dir")? {
                    Some(dir) => guard.verify_output_dir(Path::new(&dir))?,
                    None => {
                        let parent = safe_input.parent().ok_or_else(|| {
                            WhixpiError::InvalidInput("cannot derive input parent dir".to_string())
                        })?;
                        guard.verify_output_dir(parent)?
                    }
                };

                let mode = match optional_str(&args, "mode")? {
                    Some(m) => m.parse::<ContentMode>()?,
                    None => cfg.default_mode,
                };
                let language = parse_language_arg(&args)?;
                let model_id = optional_str(&args, "model_id")?;
                let timing_overrides = parse_timing_overrides_arg(&args)?;
                let formats = parse_formats_arg(&args, &cfg.default_formats)?;

                let mut engine = auto_select_engine_checked(
                    &self.paths,
                    &cfg,
                    &sec,
                    model_id.as_deref(),
                    false,
                )?;
                let req = TranscribeRequest {
                    job_id: new_job_id(),
                    input_path: safe_input,
                    output_dir: Some(target_out_dir),
                    mode,
                    language,
                    formats,
                    glossary: cfg.glossary,
                    timing_overrides,
                    model_id,
                };
                let result = run_transcribe_pipeline(&req, engine.as_mut(), None, |_| {})?;
                to_value(&result.summary)
            }
            "whixpi_batch_transcribe" => {
                let cfg = load_app_config(&self.paths)?;
                let guard = AllowedRootsGuard::new(&sec.allowed_roots)?;
                let raw_paths = parse_batch_input_paths(&args)?;
                let shared_out_dir = match optional_str(&args, "output_dir")? {
                    Some(dir) => Some(guard.verify_output_dir(Path::new(&dir))?),
                    None => None,
                };
                let mode = match optional_str(&args, "mode")? {
                    Some(m) => m.parse::<ContentMode>()?,
                    None => cfg.default_mode,
                };
                let language = parse_language_arg(&args)?;
                let model_id = optional_str(&args, "model_id")?;
                let timing_overrides = parse_timing_overrides_arg(&args)?;
                let formats = parse_formats_arg(&args, &cfg.default_formats)?;

                // Fail-closed security pre-check across every entry before starting any job.
                let mut prepared: Vec<Result<(PathBuf, PathBuf)>> =
                    Vec::with_capacity(raw_paths.len());
                for raw_path in &raw_paths {
                    match guard.verify_input_path(Path::new(raw_path)) {
                        Ok(safe_input) => {
                            let target_dir = match &shared_out_dir {
                                Some(dir) => dir.clone(),
                                None => {
                                    let Some(parent) = safe_input.parent() else {
                                        prepared.push(Err(WhixpiError::InvalidInput(
                                            "cannot derive input parent dir".to_string(),
                                        )));
                                        continue;
                                    };
                                    match guard.verify_output_dir(parent) {
                                        Ok(verified) => verified,
                                        Err(
                                            e @ (WhixpiError::PathOutsideAllowedRoots
                                            | WhixpiError::SecurityViolation(_)),
                                        ) => return Err(e),
                                        Err(other) => {
                                            prepared.push(Err(other));
                                            continue;
                                        }
                                    }
                                }
                            };
                            prepared.push(Ok((safe_input, target_dir)));
                        }
                        Err(
                            e @ (WhixpiError::PathOutsideAllowedRoots
                            | WhixpiError::SecurityViolation(_)),
                        ) => return Err(e),
                        Err(other) => prepared.push(Err(other)),
                    }
                }

                let mut engine = auto_select_engine_checked(
                    &self.paths,
                    &cfg,
                    &sec,
                    model_id.as_deref(),
                    false,
                )?;
                let mut succeeded = 0_usize;
                let mut failed = 0_usize;
                let mut items = Vec::with_capacity(prepared.len());
                let mut used_stems: HashMap<(PathBuf, String), usize> = HashMap::new();
                let mut reserved_dirs: HashSet<PathBuf> = HashSet::new();

                for (index, entry) in prepared.into_iter().enumerate() {
                    let (safe_input, base_out_dir) = match entry {
                        Ok(pair) => pair,
                        Err(err) => {
                            failed += 1;
                            items.push(json!({
                                "index": index,
                                "ok": false,
                                "exit_code": err.exit_code(),
                                "error": whixpi_log::sanitize_line(&err.to_string())
                            }));
                            continue;
                        }
                    };

                    // Re-read security.toml and re-verify AllowedRoots before every batch item
                    // to catch mid-batch kill-switch shutoffs and symlink/junction TOCTOU swaps.
                    let fresh_sec = load_security_config(&self.paths)?;
                    fresh_sec.check_permission(McpPermission::BatchQueue)?;
                    if engine.allow_unverified_local_models()
                        && !fresh_sec.allow_unverified_local_models
                    {
                        engine = auto_select_engine_checked(
                            &self.paths,
                            &cfg,
                            &fresh_sec,
                            model_id.as_deref(),
                            false,
                        )?;
                    }
                    let fresh_guard = AllowedRootsGuard::new(&fresh_sec.allowed_roots)?;
                    let rechecked_input = match fresh_guard.verify_input_path(&safe_input) {
                        Ok(p) => p,
                        Err(
                            e @ (WhixpiError::PathOutsideAllowedRoots
                            | WhixpiError::SecurityViolation(_)),
                        ) => return Err(e),
                        Err(err) => {
                            failed += 1;
                            items.push(json!({
                                "index": index,
                                "ok": false,
                                "exit_code": err.exit_code(),
                                "error": whixpi_log::sanitize_line(&err.to_string())
                            }));
                            continue;
                        }
                    };

                    // Prevent silent overwrites when multiple inputs share the same output_dir and stem.
                    let target_out_dir = match rechecked_input
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .and_then(|s| whixpi_security::sanitize_output_stem(s).ok())
                    {
                        Some(stem) => {
                            let stem_key = stem.to_lowercase();
                            let count = used_stems
                                .entry((base_out_dir.clone(), stem_key.clone()))
                                .or_insert(0);
                            *count += 1;
                            if *count > 1 {
                                let mut suffix = *count;
                                loop {
                                    let candidate =
                                        base_out_dir.join(format!("{stem_key}_{suffix}"));
                                    if !candidate.exists() && !reserved_dirs.contains(&candidate) {
                                        reserved_dirs.insert(candidate.clone());
                                        break candidate;
                                    }
                                    suffix += 1;
                                }
                            } else {
                                base_out_dir
                            }
                        }
                        None => base_out_dir,
                    };

                    let rechecked_out_dir = match fresh_guard.verify_output_dir(&target_out_dir) {
                        Ok(p) => p,
                        Err(
                            e @ (WhixpiError::PathOutsideAllowedRoots
                            | WhixpiError::SecurityViolation(_)),
                        ) => return Err(e),
                        Err(err) => {
                            failed += 1;
                            items.push(json!({
                                "index": index,
                                "ok": false,
                                "exit_code": err.exit_code(),
                                "error": whixpi_log::sanitize_line(&err.to_string())
                            }));
                            continue;
                        }
                    };

                    let req = TranscribeRequest {
                        job_id: new_job_id(),
                        input_path: rechecked_input,
                        output_dir: Some(rechecked_out_dir),
                        mode,
                        language,
                        formats: formats.clone(),
                        glossary: cfg.glossary.clone(),
                        timing_overrides: timing_overrides.clone(),
                        model_id: model_id.clone(),
                    };
                    match run_transcribe_pipeline(&req, engine.as_mut(), None, |_| {}) {
                        Ok(result) => {
                            succeeded += 1;
                            items.push(json!({
                                "index": index,
                                "ok": true,
                                "job_id": result.summary.job_id,
                                "status": result.summary.status,
                                "mode": result.summary.mode,
                                "word_count": result.summary.word_count,
                                "sentence_count": result.summary.sentence_count,
                                "warning_count": result.summary.warning_count,
                                "output_file_count": result.summary.output_files.len(),
                                "elapsed_ms": result.summary.elapsed_ms
                            }));
                        }
                        Err(err) => {
                            failed += 1;
                            items.push(json!({
                                "index": index,
                                "ok": false,
                                "exit_code": err.exit_code(),
                                "error": whixpi_log::sanitize_line(&err.to_string())
                            }));
                        }
                    }
                }

                Ok(json!({
                    "total": items.len(),
                    "succeeded": succeeded,
                    "failed": failed,
                    "items": items
                }))
            }
            "whixpi_reexport" => {
                let guard = AllowedRootsGuard::new(&sec.allowed_roots)?;
                let raw_timing = required_str(&args, "timing_path")?;
                let safe_timing = guard.verify_input_path(Path::new(&raw_timing))?;

                let out_dir: PathBuf = match optional_str(&args, "output_dir")? {
                    Some(dir) => guard.verify_output_dir(Path::new(&dir))?,
                    None => {
                        let parent = safe_timing.parent().ok_or_else(|| {
                            WhixpiError::InvalidInput("cannot derive timing parent dir".to_string())
                        })?;
                        guard.verify_output_dir(parent)?
                    }
                };

                let formats = parse_formats_arg(&args, &[OutputFormat::DmmPackage])?;
                let edits_val = args.get("edits").ok_or_else(|| {
                    WhixpiError::InvalidInput("whixpi_reexport requires 'edits' array".to_string())
                })?;
                let edits: Vec<WordEdit> = serde_json::from_value(edits_val.clone())
                    .map_err(|e| WhixpiError::InvalidInput(format!("invalid edits array: {e}")))?;

                let doc = crate::pipeline::load_timing_doc(&safe_timing)?;
                let raw_stem = safe_timing
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| {
                        WhixpiError::InvalidInput("timing file name not valid UTF-8".to_string())
                    })?;
                let stem = whixpi_security::sanitize_output_stem(
                    raw_stem
                        .strip_suffix("_veri_timing")
                        .or_else(|| raw_stem.strip_suffix("_veri"))
                        .unwrap_or(raw_stem),
                )?;
                let res = crate::pipeline::apply_edits_and_reexport(
                    doc,
                    &edits,
                    &formats,
                    &out_dir.join(stem),
                )?;
                to_value(&res)
            }
            "whixpi_config_get" => {
                let cfg = load_app_config(&self.paths)?;
                let key = optional_str(&args, "key")?;
                let raw_val = get_app_config_value(&cfg, key.as_deref())?;
                Ok(mask_mcp_config_value(raw_val, key.as_deref()))
            }
            "whixpi_config_set" => {
                let key = required_str(&args, "key")?;
                let value = args.get("value").ok_or_else(|| {
                    WhixpiError::InvalidInput("whixpi_config_set requires 'value'".to_string())
                })?;
                let value_str = match value {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                let mut cfg = load_app_config(&self.paths)?;
                set_app_config_key(&self.paths, &mut cfg, &key, &value_str, true)?;
                Ok(json!({ "updated": true, "key": key }))
            }
            "whixpi_models_download" => {
                let cfg = load_app_config(&self.paths)?;
                let model_id = required_str(&args, "model_id")?;
                let accept_license = optional_str(&args, "accept_license_id")?;
                let manager = ModelManager::new(
                    resolve_models_dir(&self.paths, &cfg),
                    cfg.hf_endpoint_override,
                );
                let _path = manager
                    .download_model(&model_id, accept_license.as_deref())
                    .await?;
                Ok(json!({
                    "model_id": model_id,
                    "installed": true,
                    "verified": true,
                    "storage": "app_models_dir"
                }))
            }
            "whixpi_models_verify" => {
                let cfg = load_app_config(&self.paths)?;
                let model_id = required_str(&args, "model_id")?;
                let manager = ModelManager::new(
                    resolve_models_dir(&self.paths, &cfg),
                    cfg.hf_endpoint_override,
                );
                let verified = manager.verify_model(&model_id)?;
                Ok(json!({ "model_id": model_id, "verified": verified }))
            }
            "whixpi_models_remove" => {
                let cfg = load_app_config(&self.paths)?;
                let model_id = required_str(&args, "model_id")?;
                let manager = ModelManager::new(
                    resolve_models_dir(&self.paths, &cfg),
                    cfg.hf_endpoint_override,
                );
                manager.remove_model(&model_id)?;
                Ok(json!({ "model_id": model_id, "removed": true }))
            }
            "whixpi_update_check" => Ok(json!({
                "current_version": env!("CARGO_PKG_VERSION"),
                "update_policy": "manual_signed_only",
                "auto_download": false,
                "signature_required": true,
                "pubkey_pinned": is_release_pubkey_pinned(PINNED_RELEASE_PUBKEY),
                "allow_downgrades": ALLOW_DOWNGRADES,
                "release_url": OFFICIAL_RELEASE_URL_PREFIX,
                "status": "no_background_check_performed"
            })),
            "whixpi_update_apply" => {
                let raw_sig = match args.get("signature_text") {
                    None | Some(Value::Null) => "",
                    Some(Value::String(s)) => s.as_str(),
                    Some(_) => {
                        return Err(WhixpiError::InvalidInput(
                            "signature_text must be a string".to_string(),
                        ));
                    }
                };
                let signature_text = validate_update_signature(raw_sig)?;
                let trusted_pubkey = self.trusted_release_pubkey();
                if !is_release_pubkey_pinned(trusted_pubkey) {
                    return Err(WhixpiError::SignatureVerification(
                        "no pinned WHIXPI release public key configured; refusing untrusted update apply".to_string(),
                    ));
                }
                let raw_payload_path = required_str(&args, "payload_path")?;
                let guard = AllowedRootsGuard::new(&sec.allowed_roots)?;
                let safe_payload = guard.verify_input_path(Path::new(&raw_payload_path))?;
                let bytes = read_bounded_update_payload(&safe_payload, MAX_UPDATE_PAYLOAD_BYTES)?;
                verify_minisign_bytes(trusted_pubkey, signature_text, &bytes)?;
                Ok(json!({
                    "signature_verified": true,
                    "applied": false,
                    "message": "Signature verified; hand off staged package to signed installer."
                }))
            }
            other => Err(WhixpiError::InvalidInput(format!(
                "unknown MCP tool '{other}'"
            ))),
        }
    }
}

fn tool_permission(name: &str) -> Result<McpPermission> {
    match name {
        "whixpi_status"
        | "whixpi_doctor"
        | "whixpi_probe_media"
        | "whixpi_models_list"
        | "whixpi_schema"
        | "whixpi_query_transcript"
        | "whixpi_diagnostic_summary" => Ok(McpPermission::Read),
        "whixpi_transcribe" | "whixpi_reexport" => Ok(McpPermission::Transcribe),
        "whixpi_config_get" | "whixpi_config_set" => Ok(McpPermission::ConfigGlossary),
        "whixpi_models_download" | "whixpi_models_verify" | "whixpi_models_remove" => {
            Ok(McpPermission::ModelManage)
        }
        "whixpi_batch_transcribe" => Ok(McpPermission::BatchQueue),
        "whixpi_update_check" => Ok(McpPermission::UpdateCheck),
        "whixpi_update_apply" => Ok(McpPermission::UpdateApply),
        other => Err(WhixpiError::InvalidInput(format!(
            "unknown MCP tool '{other}'"
        ))),
    }
}

fn required_str(args: &Value, field: &str) -> Result<String> {
    args.get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| WhixpiError::InvalidInput(format!("missing required string '{field}'")))
}

fn optional_str(args: &Value, field: &str) -> Result<Option<String>> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_string()))
            }
        }
        Some(_) => Err(WhixpiError::InvalidInput(format!(
            "optional parameter '{field}' must be a string"
        ))),
    }
}

fn optional_f64(args: &Value, field: &str) -> Result<Option<f64>> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_f64().map(Some).ok_or_else(|| {
            WhixpiError::InvalidInput(format!("optional parameter '{field}' must be a number"))
        }),
    }
}

fn optional_query_limit(args: &Value) -> Result<usize> {
    match args.get("limit") {
        None | Some(Value::Null) => Ok(200),
        Some(v) => {
            let n = v
                .as_u64()
                .and_then(|x| usize::try_from(x).ok())
                .ok_or_else(|| {
                    WhixpiError::InvalidInput(format!(
                        "optional parameter 'limit' must be an integer between 1 and {MAX_QUERY_LIMIT}"
                    ))
                })?;
            if n == 0 || n > MAX_QUERY_LIMIT {
                return Err(WhixpiError::InvalidInput(format!(
                    "limit must be between 1 and {MAX_QUERY_LIMIT}"
                )));
            }
            Ok(n)
        }
    }
}

fn parse_formats_arg(args: &Value, defaults: &[OutputFormat]) -> Result<Vec<OutputFormat>> {
    match args.get("formats") {
        None | Some(Value::Null) => Ok(defaults.to_vec()),
        Some(Value::Array(arr)) => {
            let mut tokens = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item.as_str().ok_or_else(|| {
                    WhixpiError::InvalidInput("formats entries must be strings".to_string())
                })?;
                tokens.push(s.to_string());
            }
            parse_output_formats(&tokens, defaults)
        }
        Some(Value::String(s)) => parse_output_formats(std::slice::from_ref(s), defaults),
        Some(_) => Err(WhixpiError::InvalidInput(
            "formats must be an array of strings or comma-separated string".to_string(),
        )),
    }
}

fn sanitize_mcp_doctor_report(
    mut report: crate::pipeline::DoctorReport,
) -> crate::pipeline::DoctorReport {
    report.runtimes.ort_dll_path = None;
    report
}

fn validate_update_signature(raw: &str) -> Result<&str> {
    if raw.len() > MAX_SIGNATURE_BYTES {
        return Err(WhixpiError::InvalidInput(format!(
            "update signature exceeds maximum allowed size of {MAX_SIGNATURE_BYTES} bytes"
        )));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(WhixpiError::SignatureVerification(
            "unsigned update apply is strictly forbidden; Minisign/Ed25519 signature required"
                .to_string(),
        ));
    }
    Ok(trimmed)
}

fn validate_update_payload_size_limit(len: u64, max_bytes: u64) -> Result<()> {
    if len > max_bytes {
        return Err(WhixpiError::InvalidInput(format!(
            "update payload exceeds maximum allowed size of {max_bytes} bytes"
        )));
    }
    Ok(())
}

#[cfg(test)]
fn validate_update_payload_size(len: u64) -> Result<()> {
    validate_update_payload_size_limit(len, MAX_UPDATE_PAYLOAD_BYTES)
}

fn read_bounded_update_payload(path: &Path, max_bytes: u64) -> Result<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(WhixpiError::InvalidInput(
            "update payload path must be a regular file".to_string(),
        ));
    }
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    let actual_len = u64::try_from(bytes.len())
        .map_err(|_| WhixpiError::InvalidInput("update payload size overflow".to_string()))?;
    validate_update_payload_size_limit(actual_len, max_bytes)?;
    Ok(bytes)
}

fn mask_single_path_value(val: &Value) -> Value {
    match val {
        Value::String(s) if !s.trim().is_empty() => json!("<configured_path>"),
        _ => Value::Null,
    }
}

fn mask_mcp_config_value(mut val: Value, key: Option<&str>) -> Value {
    const PATH_KEYS: [&str; 2] = ["models_dir", "output_dir_override"];
    if let Some(raw_key) = key {
        let norm = raw_key.trim().to_ascii_lowercase().replace('-', "_");
        if PATH_KEYS.contains(&norm.as_str()) {
            return mask_single_path_value(&val);
        }
        return val;
    }
    if let Some(obj) = val.as_object_mut() {
        for field in PATH_KEYS {
            if let Some(entry) = obj.get_mut(field) {
                *entry = mask_single_path_value(entry);
            }
        }
    }
    val
}

fn to_value<T: Serialize>(value: &T) -> Result<Value> {
    serde_json::to_value(value)
        .map_err(|e| WhixpiError::Serialization(format!("serialization failed: {e}")))
}

fn parse_language_arg(args: &Value) -> Result<LanguageCode> {
    match optional_str(args, "language")? {
        Some(raw) => parse_language_code(&raw),
        None => Ok(LanguageCode::Tr),
    }
}

fn parse_timing_overrides_arg(args: &Value) -> Result<TimingOverrides> {
    match args.get("timing_overrides") {
        None | Some(Value::Null) => Ok(TimingOverrides::default()),
        Some(val @ Value::Object(_)) => serde_json::from_value(val.clone()).map_err(|e| {
            WhixpiError::InvalidInput(format!("invalid timing_overrides object: {e}"))
        }),
        Some(_) => Err(WhixpiError::InvalidInput(
            "timing_overrides must be a JSON object".to_string(),
        )),
    }
}

fn parse_batch_input_paths(args: &Value) -> Result<Vec<String>> {
    let arr = args
        .get("input_paths")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            WhixpiError::InvalidInput(
                "whixpi_batch_transcribe requires 'input_paths' string array".to_string(),
            )
        })?;
    if arr.is_empty() {
        return Err(WhixpiError::InvalidInput(
            "input_paths must contain at least 1 file".to_string(),
        ));
    }
    if arr.len() > MAX_BATCH_INPUTS {
        return Err(WhixpiError::InvalidInput(format!(
            "input_paths exceeds maximum batch size of {MAX_BATCH_INPUTS} files"
        )));
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                WhixpiError::InvalidInput(
                    "input_paths entries must be non-empty strings".to_string(),
                )
            })?;
        out.push(s.to_string());
    }
    Ok(out)
}

async fn read_line_bounded_async<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<BoundedLine> {
    let mut buf: Vec<u8> = Vec::new();
    let mut exceeded = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            push_bounded_segment(&mut buf, &mut exceeded, &available[..pos], max_bytes);
            reader.consume(pos + 1);
            return Ok(finalize_bounded_line(buf, exceeded, max_bytes));
        }
        let avail_len = available.len();
        push_bounded_segment(&mut buf, &mut exceeded, available, max_bytes);
        reader.consume(avail_len);
    }

    if exceeded {
        Ok(BoundedLine::TooLong)
    } else if buf.is_empty() {
        Ok(BoundedLine::Eof)
    } else {
        Ok(finalize_bounded_line(buf, false, max_bytes))
    }
}

async fn run_mcp_loop<R, W>(dispatcher: &McpDispatcher, mut reader: R, mut writer: W) -> Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWriteExt + Unpin,
{
    loop {
        let line = match read_line_bounded_async(&mut reader, MAX_STDIO_LINE_BYTES).await? {
            BoundedLine::Eof => break,
            BoundedLine::TooLong => {
                let resp = JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32600,
                        message: format!(
                            "request line exceeds maximum allowed size of {MAX_STDIO_LINE_BYTES} bytes"
                        ),
                    }),
                };
                if let Ok(text) = serde_json::to_string(&resp) {
                    writer.write_all(text.as_bytes()).await?;
                    writer.write_all(b"\n").await?;
                    writer.flush().await?;
                }
                continue;
            }
            BoundedLine::InvalidUtf8 => {
                let resp = JsonRpcResponse {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(JsonRpcError {
                        code: -32700,
                        message: "parse error: request line contains invalid UTF-8".to_string(),
                    }),
                };
                if let Ok(text) = serde_json::to_string(&resp) {
                    writer.write_all(text.as_bytes()).await?;
                    writer.write_all(b"\n").await?;
                    writer.flush().await?;
                }
                continue;
            }
            BoundedLine::Line(l) => l,
        };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = dispatcher.dispatch_json_rpc_line(&line).await {
            writer.write_all(reply.as_bytes()).await?;
            writer.write_all(b"\n").await?;
            writer.flush().await?;
        }
    }
    Ok(())
}

/// Runs the stdio JSON-RPC 2.0 MCP server loop (zero listening ports).
pub async fn run_mcp_stdio(paths: AppPaths) -> Result<()> {
    let dispatcher = McpDispatcher::new(paths);
    let stdin = BufReader::new(tokio::io::stdin());
    let stdout = tokio::io::stdout();
    run_mcp_loop(&dispatcher, stdin, stdout).await
}

#[must_use]
pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "whixpi_status",
            "description": "[Switch 1: Read] Return WHIXPI version, VRAM summary, portable mode, and zero-port/zero-telemetry status.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "whixpi_doctor",
            "description": "[Switch 1: Read] Return hardware, FFmpeg source, model statuses, and privacy-safe security switch summary.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "whixpi_probe_media",
            "description": "[Switch 1: Read] Inspect container, codec, sample rate, and channels of a media file inside AllowedRoots.",
            "inputSchema": {
                "type": "object",
                "properties": { "path": { "type": "string" } },
                "required": ["path"]
            }
        },
        {
            "name": "whixpi_models_list",
            "description": "[Switch 1: Read] List built-in catalog models, licenses, install and SHA-256 verification status.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "whixpi_schema",
            "description": "[Switch 1: Read] Return DMM schema 1.0, ContentMode presets, output formats, and exit codes.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "whixpi_query_transcript",
            "description": "[Switch 1: Read] Search a *_veri_timing.json file by keyword, low alignment score, or time range inside AllowedRoots.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "timing_path": { "type": "string" },
                    "search": { "type": "string" },
                    "low_confidence": { "type": "number", "minimum": 0.0, "maximum": 1.0 },
                    "range": { "type": "string", "description": "start:end in seconds" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 5000 }
                },
                "required": ["timing_path"]
            }
        },
        {
            "name": "whixpi_diagnostic_summary",
            "description": "[Switch 1: Read] Build a redacted diagnostic summary safe for troubleshooting.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "whixpi_transcribe",
            "description": "[Switch 2: Transcribe] Run the transcription pipeline inside AllowedRoots.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_path": { "type": "string" },
                    "output_dir": { "type": "string" },
                    "mode": { "type": "string", "enum": ["video", "film", "music", "podcast"] },
                    "language": { "type": "string", "enum": ["tr", "en", "auto"] },
                    "model_id": { "type": "string" },
                    "formats": { "type": "array", "items": { "type": "string" } },
                    "timing_overrides": {
                        "type": "object",
                        "properties": {
                            "bridge_ms": { "type": "integer", "minimum": 0, "maximum": 5000 },
                            "word_bridge_ms": { "type": "integer", "minimum": 0, "maximum": 5000 },
                            "base_limit": { "type": "integer", "minimum": 10, "maximum": 2000 },
                            "max_lines": { "type": "integer", "minimum": 0, "maximum": 20 },
                            "max_words": { "type": "integer", "minimum": 0 }
                        }
                    }
                },
                "required": ["input_path"]
            }
        },
        {
            "name": "whixpi_batch_transcribe",
            "description": "[Switch 5: BatchQueue] Transcribe 1..=25 files inside AllowedRoots with per-item success/failure isolation and redacted paths.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input_paths": {
                        "type": "array",
                        "items": { "type": "string" },
                        "minItems": 1,
                        "maxItems": 25
                    },
                    "output_dir": { "type": "string" },
                    "mode": { "type": "string", "enum": ["video", "film", "music", "podcast"] },
                    "language": { "type": "string", "enum": ["tr", "en", "auto"] },
                    "model_id": { "type": "string" },
                    "formats": { "type": "array", "items": { "type": "string" } },
                    "timing_overrides": {
                        "type": "object",
                        "properties": {
                            "bridge_ms": { "type": "integer", "minimum": 0, "maximum": 5000 },
                            "word_bridge_ms": { "type": "integer", "minimum": 0, "maximum": 5000 },
                            "base_limit": { "type": "integer", "minimum": 10, "maximum": 2000 },
                            "max_lines": { "type": "integer", "minimum": 0, "maximum": 20 },
                            "max_words": { "type": "integer", "minimum": 0 }
                        }
                    }
                },
                "required": ["input_paths"]
            }
        },
        {
            "name": "whixpi_reexport",
            "description": "[Switch 2: Transcribe] Apply 1-based word edits to a DMM timing file and re-export outputs inside AllowedRoots.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "timing_path": { "type": "string" },
                    "output_dir": { "type": "string" },
                    "formats": { "type": "array", "items": { "type": "string" } },
                    "edits": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "word_id": { "type": "integer", "minimum": 1 },
                                "new_word": { "type": "string" },
                                "new_start": { "type": "number" },
                                "new_end": { "type": "number" }
                            },
                            "required": ["word_id", "new_word"]
                        }
                    }
                },
                "required": ["timing_path", "edits"]
            }
        },
        {
            "name": "whixpi_config_get",
            "description": "[Switch 3: ConfigGlossary] Read non-security config.toml settings.",
            "inputSchema": {
                "type": "object",
                "properties": { "key": { "type": "string" } }
            }
        },
        {
            "name": "whixpi_config_set",
            "description": "[Switch 3: ConfigGlossary] Mutate non-security preferences or glossary only. security.toml, mcp_*, allowed_roots, log_redaction, allow_unverified_local_models, models_dir, output_dir_override, hf_endpoint_override, and check_updates_on_start are strictly blocked.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "key": { "type": "string" },
                    "value": {}
                },
                "required": ["key", "value"]
            }
        },
        {
            "name": "whixpi_models_download",
            "description": "[Switch 4: ModelManage] Download a commit-SHA + SHA-256 pinned model from the built-in catalog.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "model_id": { "type": "string" },
                    "accept_license_id": { "type": "string" }
                },
                "required": ["model_id"]
            }
        },
        {
            "name": "whixpi_models_verify",
            "description": "[Switch 4: ModelManage] Verify SHA-256 checksums of an installed model.",
            "inputSchema": {
                "type": "object",
                "properties": { "model_id": { "type": "string" } },
                "required": ["model_id"]
            }
        },
        {
            "name": "whixpi_models_remove",
            "description": "[Switch 4: ModelManage] Remove an installed model from the models directory.",
            "inputSchema": {
                "type": "object",
                "properties": { "model_id": { "type": "string" } },
                "required": ["model_id"]
            }
        },
        {
            "name": "whixpi_update_check",
            "description": "[Switch 6a: UpdateCheck] Return manual update policy and official release URL (no silent downloads).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "whixpi_update_apply",
            "description": "[Switch 6b: UpdateApply] Verify a Minisign/Ed25519 signature against the pinned release key. Unsigned updates are always rejected.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "payload_path": { "type": "string" },
                    "signature_text": { "type": "string" }
                },
                "required": ["payload_path", "signature_text"]
            }
        }
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use whixpi_core::SecurityConfig;
    use whixpi_platform::save_security_config_human_only;

    fn test_paths(root: &Path) -> AppPaths {
        AppPaths {
            config_dir: root.join("config"),
            models_dir: root.join("models"),
            logs_dir: root.join("logs"),
            cache_dir: root.join("cache"),
            portable: true,
        }
    }

    #[tokio::test]
    async fn master_switch_off_blocks_every_tool()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let paths = test_paths(dir.path());
        std::fs::create_dir_all(&paths.config_dir)?;
        save_security_config_human_only(&paths, &SecurityConfig::default())?;

        let dispatcher = McpDispatcher::new(paths);
        for tool in [
            "whixpi_status",
            "whixpi_doctor",
            "whixpi_probe_media",
            "whixpi_models_list",
            "whixpi_schema",
            "whixpi_query_transcript",
            "whixpi_diagnostic_summary",
            "whixpi_transcribe",
            "whixpi_reexport",
            "whixpi_config_get",
            "whixpi_config_set",
            "whixpi_models_download",
            "whixpi_models_verify",
            "whixpi_models_remove",
            "whixpi_batch_transcribe",
            "whixpi_update_check",
            "whixpi_update_apply",
        ] {
            let err = dispatcher.dispatch_tool_call(tool, json!({})).await;
            assert!(
                matches!(err, Err(WhixpiError::McpPermissionDenied(_))),
                "expected McpPermissionDenied for {tool}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn six_switches_enforce_granular_permissions()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let paths = test_paths(dir.path());
        std::fs::create_dir_all(&paths.config_dir)?;

        let sec = SecurityConfig {
            mcp_enabled: true,
            mcp_allow_read: true,
            mcp_allow_transcribe: false,
            mcp_allow_config_glossary: false,
            mcp_allow_model_manage: false,
            mcp_allow_batch_queue: false,
            mcp_allow_update_check: false,
            mcp_allow_update_apply: false,
            allowed_roots: vec![dir.path().to_string_lossy().into_owned()],
            allow_unverified_local_models: false,
            ..SecurityConfig::default()
        };
        save_security_config_human_only(&paths, &sec)?;

        let dispatcher = McpDispatcher::new(paths);
        let status = dispatcher
            .dispatch_tool_call("whixpi_status", json!({}))
            .await?;
        assert_eq!(status.get("listening_ports"), Some(&json!(0)));

        for denied in [
            "whixpi_transcribe",
            "whixpi_reexport",
            "whixpi_config_get",
            "whixpi_config_set",
            "whixpi_models_download",
            "whixpi_models_verify",
            "whixpi_models_remove",
            "whixpi_batch_transcribe",
            "whixpi_update_check",
            "whixpi_update_apply",
        ] {
            let err = dispatcher.dispatch_tool_call(denied, json!({})).await;
            assert!(
                matches!(err, Err(WhixpiError::McpPermissionDenied(_))),
                "expected McpPermissionDenied for {denied}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn adversarial_privilege_escalation_is_blocked_even_with_config_switch_on()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let paths = test_paths(dir.path());
        std::fs::create_dir_all(&paths.config_dir)?;

        let sec = SecurityConfig {
            mcp_enabled: true,
            mcp_allow_config_glossary: true,
            allowed_roots: vec![dir.path().to_string_lossy().into_owned()],
            ..SecurityConfig::default()
        };
        save_security_config_human_only(&paths, &sec)?;

        let dispatcher = McpDispatcher::new(paths);
        for key in [
            "mcp_enabled",
            "mcp_allow_read",
            "mcp_allow_model_manage",
            "mcp_allow_update_apply",
            "allowed_roots",
            "security_version",
            "security.toml",
            "log_redaction",
            "allow_unverified_local_models",
            "models_dir",
            "output_dir_override",
        ] {
            let err = dispatcher
                .dispatch_tool_call("whixpi_config_set", json!({ "key": key, "value": "true" }))
                .await;
            assert!(
                matches!(err, Err(WhixpiError::PrivilegeEscalationBlocked(_))),
                "expected PrivilegeEscalationBlocked for {key}"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn unsigned_update_apply_is_strictly_rejected()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let paths = test_paths(dir.path());
        std::fs::create_dir_all(&paths.config_dir)?;
        let payload = dir.path().join("update.bin");
        std::fs::write(&payload, b"dummy")?;

        let sec = SecurityConfig {
            mcp_enabled: true,
            mcp_allow_update_apply: true,
            allowed_roots: vec![dir.path().to_string_lossy().into_owned()],
            ..SecurityConfig::default()
        };
        save_security_config_human_only(&paths, &sec)?;

        let dispatcher = McpDispatcher::new(paths);
        let err_missing = dispatcher
            .dispatch_tool_call(
                "whixpi_update_apply",
                json!({ "payload_path": payload.to_string_lossy(), "signature_text": "" }),
            )
            .await;
        assert!(matches!(
            err_missing,
            Err(WhixpiError::SignatureVerification(_))
        ));

        let err_unpinned = dispatcher
            .dispatch_tool_call(
                "whixpi_update_apply",
                json!({ "payload_path": payload.to_string_lossy(), "signature_text": "untrusted-sig" }),
            )
            .await;
        assert!(matches!(
            err_unpinned,
            Err(WhixpiError::SignatureVerification(_))
        ));
        Ok(())
    }

    #[tokio::test]
    async fn json_rpc_initialize_and_tools_list_return_17_tools()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let dispatcher = McpDispatcher::new(test_paths(dir.path()));

        let notif = dispatcher
            .dispatch_json_rpc_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .await;
        assert!(notif.is_none());

        let init = dispatcher
            .dispatch_json_rpc_line(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#)
            .await
            .ok_or("missing initialize reply")?;
        let init_val: Value = serde_json::from_str(&init)?;
        assert_eq!(init_val["result"]["serverInfo"]["name"], "whixpi");

        let list = dispatcher
            .dispatch_json_rpc_line(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#)
            .await
            .ok_or("missing tools/list reply")?;
        let list_val: Value = serde_json::from_str(&list)?;
        let count = list_val["result"]["tools"].as_array().map_or(0, Vec::len);
        assert_eq!(count, 17);
        Ok(())
    }

    fn write_tiny_wav(path: &Path) -> std::result::Result<(), Box<dyn std::error::Error>> {
        let sr: u32 = 16_000;
        let samples = 1600_usize;
        let data_bytes = (samples * 2) as u32;
        let mut buf = Vec::with_capacity(44 + data_bytes as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        buf.extend_from_slice(b"WAVEfmt ");
        buf.extend_from_slice(&16_u32.to_le_bytes());
        buf.extend_from_slice(&1_u16.to_le_bytes());
        buf.extend_from_slice(&1_u16.to_le_bytes());
        buf.extend_from_slice(&sr.to_le_bytes());
        buf.extend_from_slice(&(sr * 2).to_le_bytes());
        buf.extend_from_slice(&2_u16.to_le_bytes());
        buf.extend_from_slice(&16_u16.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_bytes.to_le_bytes());
        buf.resize(44 + data_bytes as usize, 0);
        std::fs::write(path, buf)?;
        Ok(())
    }

    #[tokio::test]
    async fn transcribe_honors_language_model_id_and_timing_overrides()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root_dir = tempfile::tempdir()?;
        let paths = test_paths(root_dir.path());
        std::fs::create_dir_all(&paths.config_dir)?;
        let wav_ok = root_dir.path().join("sample.wav");
        write_tiny_wav(&wav_ok)?;

        let sec = SecurityConfig {
            mcp_enabled: true,
            mcp_allow_transcribe: true,
            allowed_roots: vec![root_dir.path().to_string_lossy().into_owned()],
            ..SecurityConfig::default()
        };
        save_security_config_human_only(&paths, &sec)?;
        let dispatcher = McpDispatcher::new(paths);

        let err = dispatcher
            .dispatch_tool_call(
                "whixpi_transcribe",
                json!({
                    "input_path": wav_ok.to_string_lossy(),
                    "language": "en",
                    "model_id": "nonexistent-model",
                    "timing_overrides": { "max_lines": 1, "max_words": 3 }
                }),
            )
            .await;
        assert!(matches!(err, Err(WhixpiError::ModelNotFound(_))));
        Ok(())
    }

    #[tokio::test]
    async fn batch_transcribe_enforces_switch5_bounds_allowed_roots_and_partial_isolation()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root_dir = tempfile::tempdir()?;
        let outside_dir = tempfile::tempdir()?;
        let paths = test_paths(root_dir.path());
        std::fs::create_dir_all(&paths.config_dir)?;
        let out_dir = root_dir.path().join("out");
        std::fs::create_dir_all(&out_dir)?;

        let wav_ok = root_dir.path().join("ok.wav");
        write_tiny_wav(&wav_ok)?;
        let wav_missing = root_dir.path().join("missing.wav");
        let wav_outside = outside_dir.path().join("outside.wav");
        write_tiny_wav(&wav_outside)?;

        // Switch 5 OFF -> rejected.
        let sec_off = SecurityConfig {
            mcp_enabled: true,
            mcp_allow_batch_queue: false,
            allowed_roots: vec![root_dir.path().to_string_lossy().into_owned()],
            ..SecurityConfig::default()
        };
        save_security_config_human_only(&paths, &sec_off)?;
        let dispatcher = McpDispatcher::new(paths.clone());
        let off_err = dispatcher
            .dispatch_tool_call(
                "whixpi_batch_transcribe",
                json!({ "input_paths": [wav_ok.to_string_lossy()] }),
            )
            .await;
        assert!(matches!(off_err, Err(WhixpiError::McpPermissionDenied(_))));

        // Switch 5 ON.
        let sec_on = SecurityConfig {
            mcp_enabled: true,
            mcp_allow_batch_queue: true,
            allowed_roots: vec![root_dir.path().to_string_lossy().into_owned()],
            ..SecurityConfig::default()
        };
        save_security_config_human_only(&paths, &sec_on)?;

        // Empty array -> rejected.
        let empty_err = dispatcher
            .dispatch_tool_call("whixpi_batch_transcribe", json!({ "input_paths": [] }))
            .await;
        assert!(matches!(empty_err, Err(WhixpiError::InvalidInput(_))));

        // >25 files -> rejected.
        let too_many: Vec<String> = (0..26).map(|i| format!("file_{i}.wav")).collect();
        let cap_err = dispatcher
            .dispatch_tool_call(
                "whixpi_batch_transcribe",
                json!({ "input_paths": too_many }),
            )
            .await;
        assert!(matches!(cap_err, Err(WhixpiError::InvalidInput(_))));

        // Outside AllowedRoots -> fail-closed rejection.
        let outside_err = dispatcher
            .dispatch_tool_call(
                "whixpi_batch_transcribe",
                json!({
                    "input_paths": [
                        wav_ok.to_string_lossy(),
                        wav_outside.to_string_lossy()
                    ],
                    "output_dir": out_dir.to_string_lossy()
                }),
            )
            .await;
        assert!(matches!(
            outside_err,
            Err(WhixpiError::PathOutsideAllowedRoots)
        ));

        // Valid file + missing in-root file -> independent summary with raw paths redacted.
        let _pipeline_guard = crate::pipeline::PIPELINE_TEST_LOCK.lock().await;
        let batch_res = dispatcher
            .dispatch_tool_call(
                "whixpi_batch_transcribe",
                json!({
                    "input_paths": [
                        wav_ok.to_string_lossy(),
                        wav_missing.to_string_lossy()
                    ],
                    "output_dir": out_dir.to_string_lossy(),
                    "mode": "podcast",
                    "language": "en",
                    "formats": ["plain_txt"],
                    "timing_overrides": { "max_lines": 1, "max_words": 4 }
                }),
            )
            .await?;
        assert_eq!(batch_res["total"], json!(2));
        assert_eq!(batch_res["succeeded"], json!(1));
        assert_eq!(batch_res["failed"], json!(1));
        assert_eq!(batch_res["items"][0]["ok"], json!(true));
        assert_eq!(batch_res["items"][1]["ok"], json!(false));
        let serialized = batch_res.to_string();
        assert!(
            !serialized.contains(&wav_ok.to_string_lossy().into_owned()),
            "raw input path must not leak in batch summary"
        );
        assert!(
            !serialized.contains(&out_dir.to_string_lossy().into_owned()),
            "raw output path must not leak in batch summary"
        );
        Ok(())
    }

    #[tokio::test]
    async fn mcp_bounded_line_loop_rejects_oversized_line_and_recovers()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let dispatcher = McpDispatcher::new(test_paths(dir.path()));

        let mut input = Vec::with_capacity(MAX_STDIO_LINE_BYTES + 128);
        input.extend(std::iter::repeat_n(b'a', MAX_STDIO_LINE_BYTES + 32));
        input.extend_from_slice(
            b"\n{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"ping\",\"params\":{}}\n",
        );

        let mut out = Vec::new();
        run_mcp_loop(
            &dispatcher,
            BufReader::new(std::io::Cursor::new(input)),
            &mut out,
        )
        .await?;

        let text = String::from_utf8(out)?;
        let lines: Vec<Value> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(serde_json::from_str)
            .collect::<std::result::Result<_, _>>()?;
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["error"]["code"], json!(-32600));
        assert_eq!(lines[1]["id"], json!(7));
        assert_eq!(lines[1]["result"], json!({}));
        Ok(())
    }

    #[tokio::test]
    async fn mcp_bounded_line_loop_handles_invalid_utf8_and_crlf_boundary()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let exact_crlf = format!("{}\r\n", "c".repeat(16));
        assert_eq!(
            read_line_bounded_async(&mut BufReader::new(std::io::Cursor::new(exact_crlf)), 16)
                .await?,
            BoundedLine::Line("c".repeat(16))
        );

        let dir = tempfile::tempdir()?;
        let dispatcher = McpDispatcher::new(test_paths(dir.path()));
        let mut input = Vec::new();
        input.extend_from_slice(b"{\"jsonrpc\":\xFF}\n");
        input.extend_from_slice(
            b"{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"ping\",\"params\":{}}\r\n",
        );

        let mut out = Vec::new();
        run_mcp_loop(
            &dispatcher,
            BufReader::new(std::io::Cursor::new(input)),
            &mut out,
        )
        .await?;

        let text = String::from_utf8(out)?;
        let lines: Vec<Value> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(serde_json::from_str)
            .collect::<std::result::Result<_, _>>()?;
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["error"]["code"], json!(-32700));
        assert_eq!(lines[1]["id"], json!(9));
        assert_eq!(lines[1]["result"], json!({}));
        Ok(())
    }

    #[tokio::test]
    async fn batch_transcribe_isolates_duplicate_stems_in_shared_output_dir()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let _pipeline_guard = crate::pipeline::PIPELINE_TEST_LOCK.lock().await;
        let root_dir = tempfile::tempdir()?;
        let paths = test_paths(root_dir.path());
        std::fs::create_dir_all(&paths.config_dir)?;
        let dir1 = root_dir.path().join("dir1");
        let dir2 = root_dir.path().join("dir2");
        let out_dir = root_dir.path().join("out");
        std::fs::create_dir_all(&dir1)?;
        std::fs::create_dir_all(&dir2)?;
        std::fs::create_dir_all(&out_dir)?;

        let clip1 = dir1.join("clip.wav");
        let clip2 = dir2.join("clip.wav");
        write_tiny_wav(&clip1)?;
        write_tiny_wav(&clip2)?;

        let sec = SecurityConfig {
            mcp_enabled: true,
            mcp_allow_batch_queue: true,
            allowed_roots: vec![root_dir.path().to_string_lossy().into_owned()],
            ..SecurityConfig::default()
        };
        save_security_config_human_only(&paths, &sec)?;
        let dispatcher = McpDispatcher::new(paths);

        let res = dispatcher
            .dispatch_tool_call(
                "whixpi_batch_transcribe",
                json!({
                    "input_paths": [clip1.to_string_lossy(), clip2.to_string_lossy()],
                    "output_dir": out_dir.to_string_lossy(),
                    "formats": ["plain_txt"]
                }),
            )
            .await?;
        assert_eq!(res["succeeded"], json!(2));
        assert_eq!(res["failed"], json!(0));
        assert!(out_dir.join("clip_duz_metin.txt").is_file());
        assert!(out_dir.join("clip_2").join("clip_duz_metin.txt").is_file());
        Ok(())
    }

    #[tokio::test]
    async fn config_get_masks_local_paths_for_full_and_single_key_reads()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let paths = test_paths(dir.path());
        std::fs::create_dir_all(&paths.config_dir)?;

        let sec = SecurityConfig {
            mcp_enabled: true,
            mcp_allow_config_glossary: true,
            allowed_roots: vec![dir.path().to_string_lossy().into_owned()],
            ..SecurityConfig::default()
        };
        save_security_config_human_only(&paths, &sec)?;

        let mut cfg = whixpi_core::AppConfig {
            models_dir: Some(r"C:\Users\SecretUser\models".to_string()),
            output_dir_override: Some(r"C:\Users\SecretUser\outputs".to_string()),
            ..whixpi_core::AppConfig::default()
        };
        whixpi_platform::save_app_config(&paths, &cfg)?;

        let dispatcher = McpDispatcher::new(paths.clone());

        let full = dispatcher
            .dispatch_tool_call("whixpi_config_get", json!({}))
            .await?;
        assert_eq!(full["models_dir"], json!("<configured_path>"));
        assert_eq!(full["output_dir_override"], json!("<configured_path>"));
        assert!(!full.to_string().contains("SecretUser"));

        let single_models = dispatcher
            .dispatch_tool_call("whixpi_config_get", json!({ "key": "MODELS-DIR" }))
            .await?;
        assert_eq!(single_models, json!("<configured_path>"));

        let single_out = dispatcher
            .dispatch_tool_call("whixpi_config_get", json!({ "key": "output_dir_override" }))
            .await?;
        assert_eq!(single_out, json!("<configured_path>"));

        cfg.models_dir = None;
        cfg.output_dir_override = Some("   ".to_string());
        whixpi_platform::save_app_config(&paths, &cfg)?;

        let cleared_full = dispatcher
            .dispatch_tool_call("whixpi_config_get", json!({}))
            .await?;
        assert_eq!(cleared_full["models_dir"], Value::Null);
        assert_eq!(cleared_full["output_dir_override"], Value::Null);

        let cleared_single = dispatcher
            .dispatch_tool_call("whixpi_config_get", json!({ "key": "models_dir" }))
            .await?;
        assert_eq!(cleared_single, Value::Null);
        Ok(())
    }

    #[test]
    fn update_payload_size_limit_rejects_oversized_inputs() {
        assert!(validate_update_payload_size(0).is_ok());
        assert!(validate_update_payload_size(MAX_UPDATE_PAYLOAD_BYTES).is_ok());
        assert!(matches!(
            validate_update_payload_size(MAX_UPDATE_PAYLOAD_BYTES + 1),
            Err(WhixpiError::InvalidInput(_))
        ));
    }

    #[test]
    fn tool_schemas_document_reexport_edits_batch_model_id_and_config_restrictions()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let defs = tool_definitions();
        let tools = defs.as_array().ok_or("tool_definitions must be an array")?;
        let find = |name: &str| -> Option<&Value> {
            tools.iter().find(|t| t["name"].as_str() == Some(name))
        };

        let reexport = find("whixpi_reexport").ok_or("missing whixpi_reexport")?;
        let items = &reexport["inputSchema"]["properties"]["edits"]["items"];
        assert_eq!(items["type"], json!("object"));
        assert_eq!(items["properties"]["word_id"]["type"], json!("integer"));
        assert_eq!(items["properties"]["word_id"]["minimum"], json!(1));
        assert_eq!(items["properties"]["new_word"]["type"], json!("string"));
        assert_eq!(items["properties"]["new_start"]["type"], json!("number"));
        assert_eq!(items["properties"]["new_end"]["type"], json!("number"));
        assert_eq!(items["required"], json!(["word_id", "new_word"]));

        let batch = find("whixpi_batch_transcribe").ok_or("missing whixpi_batch_transcribe")?;
        assert_eq!(
            batch["inputSchema"]["properties"]["model_id"]["type"],
            json!("string")
        );

        let cfg_set = find("whixpi_config_set").ok_or("missing whixpi_config_set")?;
        let desc = cfg_set["description"]
            .as_str()
            .ok_or("missing whixpi_config_set description")?;
        for restricted in [
            "models_dir",
            "output_dir_override",
            "hf_endpoint_override",
            "check_updates_on_start",
        ] {
            assert!(
                desc.contains(restricted),
                "whixpi_config_set description missing '{restricted}'"
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn batch_transcribe_forwards_model_id_to_engine_selection()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root_dir = tempfile::tempdir()?;
        let paths = test_paths(root_dir.path());
        std::fs::create_dir_all(&paths.config_dir)?;
        let wav_ok = root_dir.path().join("sample.wav");
        write_tiny_wav(&wav_ok)?;

        let sec = SecurityConfig {
            mcp_enabled: true,
            mcp_allow_batch_queue: true,
            allowed_roots: vec![root_dir.path().to_string_lossy().into_owned()],
            ..SecurityConfig::default()
        };
        save_security_config_human_only(&paths, &sec)?;
        let dispatcher = McpDispatcher::new(paths);

        let err = dispatcher
            .dispatch_tool_call(
                "whixpi_batch_transcribe",
                json!({
                    "input_paths": [wav_ok.to_string_lossy()],
                    "model_id": "nonexistent-batch-model"
                }),
            )
            .await;
        assert!(matches!(err, Err(WhixpiError::ModelNotFound(_))));
        Ok(())
    }

    #[tokio::test]
    async fn update_check_uses_shared_updater_constants_and_apply_rejects_placeholder_pubkey()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let paths = test_paths(dir.path());
        std::fs::create_dir_all(&paths.config_dir)?;
        let payload = dir.path().join("update.bin");
        std::fs::write(&payload, b"payload")?;

        let sec = SecurityConfig {
            mcp_enabled: true,
            mcp_allow_update_check: true,
            mcp_allow_update_apply: true,
            allowed_roots: vec![dir.path().to_string_lossy().into_owned()],
            ..SecurityConfig::default()
        };
        save_security_config_human_only(&paths, &sec)?;

        let mut dispatcher = McpDispatcher::new(paths);
        let check = dispatcher
            .dispatch_tool_call("whixpi_update_check", json!({}))
            .await?;
        assert_eq!(check["release_url"], json!(OFFICIAL_RELEASE_URL_PREFIX));
        assert_eq!(check["allow_downgrades"], json!(ALLOW_DOWNGRADES));
        assert_eq!(
            check["pubkey_pinned"],
            json!(is_release_pubkey_pinned(PINNED_RELEASE_PUBKEY))
        );

        dispatcher.trusted_pubkey_override = Some("PLACEHOLDER_PUBKEY".to_string());
        let err = dispatcher
            .dispatch_tool_call(
                "whixpi_update_apply",
                json!({
                    "payload_path": payload.to_string_lossy(),
                    "signature_text": "untrusted-sig"
                }),
            )
            .await;
        assert!(matches!(err, Err(WhixpiError::SignatureVerification(_))));
        Ok(())
    }

    #[tokio::test]
    async fn mcp_doctor_returns_runtimes_without_env_override()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let paths = test_paths(dir.path());
        std::fs::create_dir_all(&paths.config_dir)?;
        let sec = SecurityConfig {
            mcp_enabled: true,
            mcp_allow_read: true,
            ..SecurityConfig::default()
        };
        save_security_config_human_only(&paths, &sec)?;
        let dispatcher = McpDispatcher::new(paths);
        let report = dispatcher
            .dispatch_tool_call("whixpi_doctor", json!({}))
            .await?;
        assert!(report["runtimes"].is_object());
        assert_eq!(report["runtimes"]["ort_dll_found"], json!(false));
        assert!(report["runtimes"]["ort_dll_path"].is_null());

        let mut fake_report = build_doctor_report_with_policy(
            &test_paths(dir.path()),
            &whixpi_core::AppConfig::default(),
            &sec,
            false,
        );
        fake_report.runtimes.ort_dll_found = true;
        fake_report.runtimes.ort_dll_path = Some(r"C:\Secret\onnxruntime.dll".to_string());
        let sanitized = sanitize_mcp_doctor_report(fake_report);
        assert!(sanitized.runtimes.ort_dll_found);
        assert_eq!(sanitized.runtimes.ort_dll_path, None);
        Ok(())
    }

    #[tokio::test]
    async fn update_apply_bounds_signature_and_payload_without_toctou()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let paths = test_paths(dir.path());
        std::fs::create_dir_all(&paths.config_dir)?;
        let payload = dir.path().join("update.bin");
        std::fs::write(&payload, b"0123456789abcdef")?;

        assert_eq!(read_bounded_update_payload(&payload, 16)?.len(), 16);
        assert!(matches!(
            read_bounded_update_payload(&payload, 15),
            Err(WhixpiError::InvalidInput(_))
        ));
        assert!(matches!(
            read_bounded_update_payload(dir.path(), 64),
            Err(WhixpiError::InvalidInput(_) | WhixpiError::Io(_))
        ));

        let max_sig = "a".repeat(MAX_SIGNATURE_BYTES);
        assert_eq!(
            validate_update_signature(&max_sig)?.len(),
            MAX_SIGNATURE_BYTES
        );
        let over_sig = "a".repeat(MAX_SIGNATURE_BYTES + 1);
        assert!(matches!(
            validate_update_signature(&over_sig),
            Err(WhixpiError::InvalidInput(_))
        ));

        let sec = SecurityConfig {
            mcp_enabled: true,
            mcp_allow_update_apply: true,
            allowed_roots: vec![dir.path().to_string_lossy().into_owned()],
            ..SecurityConfig::default()
        };
        save_security_config_human_only(&paths, &sec)?;
        let dispatcher = McpDispatcher::new(paths);
        let err = dispatcher
            .dispatch_tool_call(
                "whixpi_update_apply",
                json!({
                    "payload_path": payload.to_string_lossy(),
                    "signature_text": over_sig
                }),
            )
            .await;
        assert!(matches!(err, Err(WhixpiError::InvalidInput(_))));
        Ok(())
    }

    #[tokio::test]
    async fn f2_mcp_corrupt_config_wrong_types_query_limits_and_jsonrpc_edge_cases()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let paths = test_paths(dir.path());
        std::fs::create_dir_all(&paths.config_dir)?;
        let sec = SecurityConfig {
            mcp_enabled: true,
            mcp_allow_read: true,
            mcp_allow_transcribe: true,
            mcp_allow_config_glossary: true,
            allowed_roots: vec![dir.path().to_string_lossy().into_owned()],
            ..SecurityConfig::default()
        };
        save_security_config_human_only(&paths, &sec)?;
        let dispatcher = McpDispatcher::new(paths.clone());

        // 1. Corrupt config.toml must fail closed on whixpi_config_set without overwriting file.
        let cfg_path = paths.config_dir.join("config.toml");
        let corrupt_body = "default_mode = [[[broken_toml\n";
        std::fs::write(&cfg_path, corrupt_body)?;
        let set_err = dispatcher
            .dispatch_tool_call(
                "whixpi_config_set",
                json!({ "key": "default_mode", "value": "podcast" }),
            )
            .await;
        assert!(matches!(set_err, Err(WhixpiError::Config(_))));
        assert_eq!(std::fs::read_to_string(&cfg_path)?, corrupt_body);
        std::fs::remove_file(&cfg_path)?;

        // 2. whixpi_reexport rejects wrong-typed output_dir (prevents silent in-place overwrite).
        let timing_path = dir.path().join("demo_veri_timing.json");
        std::fs::write(&timing_path, "{}")?;
        let bad_reexport = dispatcher
            .dispatch_tool_call(
                "whixpi_reexport",
                json!({
                    "timing_path": timing_path.to_string_lossy(),
                    "output_dir": [123],
                    "edits": []
                }),
            )
            .await;
        assert!(matches!(bad_reexport, Err(WhixpiError::InvalidInput(_))));

        // 3. whixpi_query_transcript rejects limit=0 and excessive limit > MAX_QUERY_LIMIT.
        let minimal_doc = whixpi_core::DmmDocument {
            schema_version: whixpi_core::DMM_SCHEMA_VERSION.to_string(),
            source: whixpi_core::SourceMetadata {
                file_name: "demo.wav".to_string(),
                language: "tr".to_string(),
                duration_seconds: Some(1.0),
            },
            status: "success".to_string(),
            warnings: Vec::new(),
            stages: std::collections::BTreeMap::new(),
            processing: whixpi_core::ProcessingMetadata {
                language: "tr".to_string(),
                model_name: "test".to_string(),
                content_mode: "video".to_string(),
                vram_profile: None,
                bridge_ms: 100,
                word_bridge_ms: 50,
                max_lines: "2".to_string(),
                max_words: "0".to_string(),
                base_limit: 75,
                alignment_engine: "none".to_string(),
                device: "cpu".to_string(),
                cuda_available: false,
                ffmpeg_source: "symphonia_native".to_string(),
                ffmpeg_executable: "symphonia_native".to_string(),
                gpu_name: None,
                compute_type: None,
            },
            sentences: vec![whixpi_core::SentenceRecord {
                id: 1,
                text: "Merhaba.".to_string(),
                start: Some(0.1),
                end: Some(0.5),
                speaker: None,
            }],
            words: vec![whixpi_core::WordRecord::from_raw(
                1,
                "Merhaba.".to_string(),
                Some(0.1),
                Some(0.5),
                Some(0.9),
            )],
            validation: whixpi_core::ValidationSummary::default(),
        };
        std::fs::write(&timing_path, serde_json::to_string(&minimal_doc)?)?;

        let zero_limit = dispatcher
            .dispatch_tool_call(
                "whixpi_query_transcript",
                json!({ "timing_path": timing_path.to_string_lossy(), "limit": 0 }),
            )
            .await;
        assert!(matches!(zero_limit, Err(WhixpiError::InvalidInput(_))));

        let huge_limit = dispatcher
            .dispatch_tool_call(
                "whixpi_query_transcript",
                json!({ "timing_path": timing_path.to_string_lossy(), "limit": MAX_QUERY_LIMIT + 1 }),
            )
            .await;
        assert!(matches!(huge_limit, Err(WhixpiError::InvalidInput(_))));

        // formats: null is accepted and falls back to defaults.
        let defaults = [OutputFormat::PlainTxt];
        assert_eq!(
            parse_formats_arg(&json!({ "formats": null }), &defaults)?,
            defaults
        );

        // 4. JSON-RPC 2.0 edge cases: "id": null, string id, batch [] (-32600), arguments: [] (-32602).
        let null_id_reply = dispatcher
            .dispatch_json_rpc_line(r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#)
            .await
            .ok_or("expected response for id: null")?;
        let null_id_val: Value = serde_json::from_str(&null_id_reply)?;
        assert_eq!(null_id_val["id"], Value::Null);
        assert_eq!(null_id_val["result"], json!({}));

        let str_id_reply = dispatcher
            .dispatch_json_rpc_line(r#"{"jsonrpc":"2.0","id":"req-42","method":"ping"}"#)
            .await
            .ok_or("expected response for string id")?;
        let str_id_val: Value = serde_json::from_str(&str_id_reply)?;
        assert_eq!(str_id_val["id"], json!("req-42"));

        let batch_reply = dispatcher
            .dispatch_json_rpc_line("[]")
            .await
            .ok_or("expected -32600 for batch array")?;
        let batch_val: Value = serde_json::from_str(&batch_reply)?;
        assert_eq!(batch_val["error"]["code"], json!(-32600));

        let bad_args_reply = dispatcher
            .dispatch_json_rpc_line(
                r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"whixpi_status","arguments":[]}}"#,
            )
            .await
            .ok_or("expected -32602 for array arguments")?;
        let bad_args_val: Value = serde_json::from_str(&bad_args_reply)?;
        assert_eq!(bad_args_val["error"]["code"], json!(-32602));

        // Notification without "id" produces no response.
        assert!(
            dispatcher
                .dispatch_json_rpc_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
                .await
                .is_none()
        );
        Ok(())
    }
}
