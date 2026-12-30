mod bundle;
mod sanitize;
mod writer;

use std::io::Write;
use std::path::Path;
use std::sync::Once;

use tracing_subscriber::filter::LevelFilter;
use whixpi_core::{LogLevel, Result};

pub use bundle::build_diagnostic_bundle;
pub use sanitize::{MAX_LOG_LINE_CHARS, sanitize_line};
pub use writer::{
    MAX_LOG_AGE_DAYS, MAX_LOG_FILE_BYTES, MAX_LOG_FILES, SanitizingRollingWriter, purge_all_logs,
};

static PANIC_HOOK_ONCE: Once = Once::new();

fn install_sanitized_panic_hook(writer: Option<SanitizingRollingWriter>) {
    PANIC_HOOK_ONCE.call_once(move || {
        std::panic::set_hook(Box::new(move |info| {
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "non-string panic payload".to_string()
            };
            let loc = info.location().map_or_else(
                || "unknown".to_string(),
                |l| format!("{}:{}:{}", l.file(), l.line(), l.column()),
            );
            let sanitized = sanitize_line(&format!("PANIC at {loc}: {payload}"));
            if let Some(ref w) = writer {
                let mut cloned = w.clone();
                let line = format!("{sanitized}\n");
                let _ = cloned.write_all(line.as_bytes());
                let _ = cloned.flush();
            }
            let _ = writeln!(std::io::stderr(), "{sanitized}");
        }));
    });
}

/// Initializes structured tracing routed strictly through `SanitizingRollingWriter`
/// and installs a sanitized panic hook. Safe to call multiple times; if a global
/// subscriber is already registered, returns `Ok(())`.
pub fn init_logging(logs_dir: &Path, level: LogLevel) -> Result<()> {
    let max_level = match level {
        LogLevel::Off => {
            install_sanitized_panic_hook(None);
            return Ok(());
        }
        LogLevel::ErrorOnly => LevelFilter::ERROR,
        LogLevel::Normal => LevelFilter::INFO,
        LogLevel::Verbose => LevelFilter::DEBUG,
    };

    let writer = SanitizingRollingWriter::new(logs_dir.to_path_buf())?;
    install_sanitized_panic_hook(Some(writer.clone()));

    let subscriber = tracing_subscriber::fmt()
        .with_writer(writer)
        .with_ansi(false)
        .with_max_level(max_level)
        .with_target(true)
        .with_thread_ids(false)
        .finish();

    let _ = tracing::subscriber::set_global_default(subscriber);
    Ok(())
}
