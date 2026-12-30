use std::sync::OnceLock;

use regex::{Captures, Regex};

pub const MAX_LOG_LINE_CHARS: usize = 1024;
const TRUNCATED_SUFFIX: &str = "…[TRUNCATED]";
const REDACTED_SECRET: &str = "[REDACTED_SECRET]";
const REDACTED_USER: &str = "<USER>";

pub(crate) struct EnvIdentity {
    profile_paths: Vec<Regex>,
    usernames: Vec<Regex>,
}

struct SanitizerPatterns {
    url_basic_auth: Option<Regex>,
    bearer_token: Option<Regex>,
    kv_secret: Option<Regex>,
    github_token: Option<Regex>,
    hf_token: Option<Regex>,
    sk_token: Option<Regex>,
    google_api_key: Option<Regex>,
    quoted_path: Option<Regex>,
}

static ENV_IDENTITY: OnceLock<EnvIdentity> = OnceLock::new();
static PATTERNS: OnceLock<SanitizerPatterns> = OnceLock::new();

fn compile(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}

fn patterns() -> &'static SanitizerPatterns {
    PATTERNS.get_or_init(|| SanitizerPatterns {
        url_basic_auth: compile(r"([A-Za-z][A-Za-z0-9+.-]*://)[^\s/@:]+:[^\s/@]+@"),
        bearer_token: compile(
            r#"(?i)\bBearer\s+(?:\\"(?:[^\\\r\n]|\\[^"\r\n])+\\"|"(?:\\.|[^"\\\r\n])+"|'[^'\r\n]+'|\\["'][^\s\x22';,)}\]]+|["'][^\s\x22';,)}\]]+|\[REDACTED_SECRET\][^\s\x22';,)}\]]*|[^\s\x22';,)}\]]+)"#,
        ),
        kv_secret: compile(
            r#"(?i)(?P<k>(?:access_token|api_key|api-key|hf_token|client_secret|password|token|secret)(?:=|(?:\\"|["'])?\s*:\s*))(?:\\"(?P<edq>(?:[^\\\r\n]|\\[^"\r\n])+)\\"|"(?P<dq>(?:\\.|[^"\\\r\n])+)"|'(?P<sq>[^'\r\n]+)'|\\["'][^\s&\x22';,)}\]]+|["'][^\s&\x22';,)}\]]+|\[REDACTED_SECRET\][^\s&\x22';,)}\]]*|[^\s&\x22';,)}\]]+)"#,
        ),
        github_token: compile(r"\b(?:github_pat_[A-Za-z0-9_]+|gh[pousr]_[A-Za-z0-9_]+)"),
        hf_token: compile(r"\bhf_[A-Za-z0-9_]+"),
        sk_token: compile(r"\bsk-[A-Za-z0-9_-]{4,}"),
        google_api_key: compile(r"\bAIza[0-9A-Za-z\-_]{16,}"),
        quoted_path: compile(
            r#"("((?:<USER>[\\/]|\\\\\?\\(?:UNC\\|[A-Za-z]:[\\/])|[A-Za-z]:[\\/]|\\\\[^\\"\r\n]+\\|/(?:Users|home|tmp|var|opt)/)[^"\r\n]*)"|'((?:<USER>[\\/]|\\\\\?\\(?:UNC\\|[A-Za-z]:[\\/])|[A-Za-z]:[\\/]|\\\\[^\\'\r\n]+\\|/(?:Users|home|tmp|var|opt)/)[^'\r\n]*)')"#,
        ),
    })
}

fn push_unique_trimmed(list: &mut Vec<String>, raw: String) {
    let trimmed = raw.trim().trim_end_matches(['\\', '/']).to_string();
    if !trimmed.is_empty()
        && !list
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&trimmed))
    {
        list.push(trimmed);
    }
}

fn build_env_identity(profile_vars: &[String], username_vars: &[String]) -> EnvIdentity {
    let mut raw_profiles = Vec::new();
    for val in profile_vars {
        push_unique_trimmed(&mut raw_profiles, val.clone());
        let slash_variant = val.replace('\\', "/");
        push_unique_trimmed(&mut raw_profiles, slash_variant);
    }
    raw_profiles.sort_by_key(|s| std::cmp::Reverse(s.len()));

    let profile_paths = raw_profiles
        .into_iter()
        .filter_map(|p| {
            let escaped = regex::escape(&p);
            compile(&format!(r#"(?i){escaped}(?P<d>$|[\\/"'\s:,;)\]}}])"#))
        })
        .collect();

    let mut raw_users = Vec::new();
    for val in username_vars {
        let trimmed = val.trim().to_string();
        if trimmed.chars().count() >= 3
            && !raw_users
                .iter()
                .any(|existing: &String| existing.eq_ignore_ascii_case(&trimmed))
        {
            raw_users.push(trimmed);
        }
    }
    raw_users.sort_by_key(|s| std::cmp::Reverse(s.len()));

    let usernames = raw_users
        .into_iter()
        .filter_map(|u| {
            let escaped = regex::escape(&u);
            if u.chars().count() == 3 {
                compile(&format!(r"(?i)\b{escaped}\b"))
            } else {
                compile(&format!(r"(?i){escaped}"))
            }
        })
        .collect();

    EnvIdentity {
        profile_paths,
        usernames,
    }
}

fn env_identity() -> &'static EnvIdentity {
    ENV_IDENTITY.get_or_init(|| {
        let mut profiles = Vec::new();
        for key in ["USERPROFILE", "HOME"] {
            if let Ok(val) = std::env::var(key) {
                profiles.push(val);
            }
        }
        let mut users = Vec::new();
        for key in ["USERNAME", "USER", "LOGNAME"] {
            if let Ok(val) = std::env::var(key) {
                users.push(val);
            }
        }
        build_env_identity(&profiles, &users)
    })
}

fn strip_trailing_punct(raw: &str) -> (&str, &str) {
    let trimmed = raw.trim_end_matches(['.', ':', '!', '?', ',', ';']);
    let suffix = &raw[trimmed.len()..];
    (trimmed, suffix)
}

fn extract_safe_ext(path: &str) -> String {
    let leaf = path.rsplit(['\\', '/']).next().unwrap_or(path);
    if let Some(dot_idx) = leaf.rfind('.')
        && dot_idx > 0
    {
        let ext = &leaf[dot_idx + 1..];
        if !ext.is_empty() && ext.len() <= 10 && ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return format!(".{}", ext.to_ascii_lowercase());
        }
    }
    "none".to_string()
}

fn format_path_token(raw_path: &str) -> String {
    let ext = extract_safe_ext(raw_path);
    let non_ascii = !raw_path.is_ascii();
    format!("<PATH:ext={ext},non_ascii={non_ascii}>")
}

fn format_user_path_token(raw_path: &str) -> String {
    // Check if the path has additional segments after the `<prefix>/<user>` root.
    let normalized = raw_path.trim_start_matches(r"\\?\").replace('\\', "/");
    let has_subpath = if let Some(idx) = normalized.to_ascii_lowercase().find("/users/") {
        let after_users = &normalized[idx + "/users/".len()..];
        after_users.contains('/') && !after_users.ends_with('/')
    } else if let Some(idx) = normalized.find("/home/") {
        let after_home = &normalized[idx + "/home/".len()..];
        after_home.contains('/') && !after_home.ends_with('/')
    } else {
        false
    };

    if has_subpath {
        let sep = if raw_path.contains('\\') { '\\' } else { '/' };
        format!("{REDACTED_USER}{sep}{}", format_path_token(raw_path))
    } else {
        REDACTED_USER.to_string()
    }
}

fn is_user_profile_path(raw_path: &str) -> bool {
    if raw_path.starts_with("<USER>") {
        return true;
    }
    let normalized = raw_path.trim_start_matches(r"\\?\").replace('\\', "/");
    let lower = normalized.to_ascii_lowercase();
    (lower.len() >= 9
        && lower.as_bytes().get(1) == Some(&b':')
        && lower[2..].starts_with("/users/"))
        || lower.starts_with("/users/")
        || lower.starts_with("/home/")
}

fn is_already_redacted_user_marker(inner: &str) -> bool {
    let Some(rest) = inner
        .strip_prefix(r"<USER>\")
        .or_else(|| inner.strip_prefix("<USER>/"))
    else {
        return false;
    };
    let Some(body) = rest.strip_prefix("<PATH:ext=") else {
        return false;
    };
    let Some((ext, tail)) = body.split_once(",non_ascii=") else {
        return false;
    };
    !ext.is_empty()
        && ext.bytes().all(|b| b == b'.' || b.is_ascii_alphanumeric())
        && matches!(tail, "true>" | "false>")
}

fn format_quoted_user_marker(inner: &str) -> String {
    let rest = inner.strip_prefix("<USER>").unwrap_or(inner);
    if rest.is_empty() {
        return REDACTED_USER.to_string();
    }
    let sep = if rest.contains('\\') { '\\' } else { '/' };
    format!("{REDACTED_USER}{sep}{}", format_path_token(rest))
}

fn replace_outside_markers(text: &str, user_re: &Regex) -> String {
    static MARKER_RE: OnceLock<Option<Regex>> = OnceLock::new();
    let Some(marker_re) = MARKER_RE
        .get_or_init(|| {
            compile(r"<USER>|<PATH:ext=[.a-z0-9]+,non_ascii=(?:true|false)>|\[REDACTED_SECRET\]")
        })
        .as_ref()
    else {
        return user_re.replace_all(text, REDACTED_USER).into_owned();
    };

    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for m in marker_re.find_iter(text) {
        let plain = &text[cursor..m.start()];
        out.push_str(&user_re.replace_all(plain, REDACTED_USER));
        out.push_str(m.as_str());
        cursor = m.end();
    }
    out.push_str(&user_re.replace_all(&text[cursor..], REDACTED_USER));
    out
}

fn is_allowlisted_hf_identifier(matched: &str) -> bool {
    matches!(
        matched,
        "hf_endpoint" | "hf_endpoint_override" | "hf_cache_dir" | "hf_mirror"
    )
}

fn truncate_utf8_chars(input: &str, max_chars: usize) -> String {
    let total_chars = input.chars().count();
    if total_chars <= max_chars {
        return input.to_string();
    }
    let suffix_chars = TRUNCATED_SUFFIX.chars().count();
    let keep = max_chars.saturating_sub(suffix_chars);
    let mut out: String = input.chars().take(keep).collect();
    out.push_str(TRUNCATED_SUFFIX);
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PathKind {
    UserMarker,
    WinUser,
    UnixUser,
    UnixSystem,
    Unc,
    WinDrive,
}

fn is_path_leading_boundary(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(ch) => matches!(
            ch,
            ' ' | '\t' | '"' | '\'' | '(' | '[' | '{' | ':' | '=' | ',' | ';'
        ),
    }
}

fn is_hard_path_delim(ch: char) -> bool {
    matches!(ch, '"' | '<' | '>' | '|' | '}' | '\r' | '\n' | '\t')
}

fn is_win_users_segment(rest: &str) -> bool {
    let lower = rest.to_ascii_lowercase();
    lower.starts_with("users\\") || lower.starts_with("users/")
}

fn match_unc_body(rest: &str) -> bool {
    let Some((server, tail)) = rest.split_once('\\') else {
        return false;
    };
    !server.is_empty()
        && !server
            .chars()
            .any(|c| c == ' ' || is_hard_path_delim(c) || matches!(c, ')' | ']' | ',' | ';' | '\''))
        && has_non_delim_char(tail)
}

fn has_non_delim_char(rest: &str) -> bool {
    rest.chars()
        .next()
        .is_some_and(|c| c != ' ' && !is_hard_path_delim(c) && !matches!(c, ')' | ']' | ',' | ';'))
}

fn match_unquoted_path_start(text: &str, idx: usize, prev: Option<char>) -> Option<PathKind> {
    let rest = &text[idx..];
    if (rest.starts_with("<USER>\\") || rest.starts_with("<USER>/"))
        && !rest.starts_with("<USER>\\<PATH:")
        && !rest.starts_with("<USER>/<PATH:")
        && has_non_delim_char(&rest["<USER>\\".len()..])
    {
        return Some(PathKind::UserMarker);
    }

    if !is_path_leading_boundary(prev) {
        return None;
    }

    if rest.len() >= 8
        && rest.is_char_boundary(8)
        && rest[..8].eq_ignore_ascii_case(r"\\?\UNC\")
        && match_unc_body(&rest[8..])
    {
        return Some(PathKind::Unc);
    }

    if rest.starts_with(r"\\?\") && rest.len() >= 7 {
        let bytes = rest.as_bytes();
        if bytes[4].is_ascii_alphabetic()
            && bytes[5] == b':'
            && (bytes[6] == b'\\' || bytes[6] == b'/')
        {
            return Some(if is_win_users_segment(&rest[7..]) {
                PathKind::WinUser
            } else {
                PathKind::WinDrive
            });
        }
    }

    if let Some(after_slashes) = rest.strip_prefix(r"\\")
        && !after_slashes.starts_with(r"?\")
        && match_unc_body(after_slashes)
    {
        return Some(PathKind::Unc);
    }

    let bytes = rest.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        if bytes[2] == b'/' && bytes.get(3) == Some(&b'/') {
            return None;
        }
        return Some(if is_win_users_segment(&rest[3..]) {
            PathKind::WinUser
        } else {
            PathKind::WinDrive
        });
    }

    for prefix in ["/Users/", "/home/"] {
        if let Some(after) = rest.strip_prefix(prefix)
            && has_non_delim_char(after)
        {
            return Some(PathKind::UnixUser);
        }
    }

    for prefix in ["/tmp/", "/var/", "/opt/"] {
        if let Some(after) = rest.strip_prefix(prefix)
            && has_non_delim_char(after)
        {
            return Some(PathKind::UnixSystem);
        }
    }

    None
}

fn has_primary_sep(tok: &str, kind: PathKind) -> bool {
    match kind {
        PathKind::UnixUser | PathKind::UnixSystem => tok.contains('/'),
        PathKind::Unc | PathKind::WinUser | PathKind::WinDrive | PathKind::UserMarker => {
            tok.contains('\\')
        }
    }
}

fn has_any_path_sep(tok: &str, kind: PathKind) -> bool {
    match kind {
        PathKind::UnixUser | PathKind::UnixSystem => tok.contains('/'),
        PathKind::Unc => tok.contains('\\'),
        PathKind::WinUser | PathKind::WinDrive | PathKind::UserMarker => {
            tok.contains('\\') || tok.contains('/')
        }
    }
}

fn token_breaks_path(tok: &str, kind: PathKind) -> bool {
    if tok.starts_with("[REDACTED_SECRET]")
        || tok.starts_with("<USER>")
        || tok.starts_with("<PATH:")
        || tok.contains("://")
    {
        return true;
    }
    if match_unquoted_path_start(tok, 0, None).is_some() {
        return true;
    }
    !has_any_path_sep(tok, kind) && tok.contains('=')
}

fn token_has_terminal_ext(tok: &str) -> bool {
    let (clean, _) = strip_trailing_punct(tok);
    let leaf = clean.rsplit(['\\', '/']).next().unwrap_or(clean);
    if let Some(dot_idx) = leaf.rfind('.')
        && dot_idx > 0
    {
        let ext = &leaf[dot_idx + 1..];
        return !ext.is_empty()
            && ext.len() <= 10
            && ext.bytes().all(|b| b.is_ascii_alphanumeric())
            && ext.bytes().any(|b| b.is_ascii_alphabetic());
    }
    false
}

fn is_trailing_log_stopword(tok: &str) -> bool {
    let lower = tok
        .trim_end_matches(['.', ':', '!', '?'])
        .to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "failed"
            | "error"
            | "denied"
            | "missing"
            | "exists"
            | "not"
            | "ok"
            | "done"
            | "succeeded"
            | "in"
            | "at"
            | "to"
            | "from"
            | "for"
            | "with"
            | "and"
            | "or"
            | "as"
            | "by"
            | "on"
            | "is"
            | "was"
            | "found"
            | "opened"
            | "saved"
            | "created"
            | "deleted"
            | "copied"
    )
}

fn scan_unquoted_path_end(text: &str, start: usize, kind: PathKind, prev: Option<char>) -> usize {
    let scan_from = if kind == PathKind::UserMarker {
        start + "<USER>".len()
    } else {
        start
    };
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut clause_rel_end = text.len() - scan_from;
    for (offset, ch) in text[scan_from..].char_indices() {
        if is_hard_path_delim(ch) || (ch == '\'' && prev == Some('\'')) {
            clause_rel_end = offset;
            break;
        }
        match ch {
            '(' => paren_depth += 1,
            ')' => {
                if paren_depth > 0 {
                    paren_depth -= 1;
                } else {
                    clause_rel_end = offset;
                    break;
                }
            }
            '[' => bracket_depth += 1,
            ']' => {
                if bracket_depth > 0 {
                    bracket_depth -= 1;
                } else {
                    clause_rel_end = offset;
                    break;
                }
            }
            _ => {}
        }
    }
    let clause = &text[scan_from..scan_from + clause_rel_end];

    let mut tokens: Vec<(usize, usize)> = Vec::new();
    let mut pos = 0usize;
    let bytes = clause.as_bytes();
    while pos < bytes.len() {
        while pos < bytes.len() && bytes[pos] == b' ' {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let tok_start = pos;
        while pos < bytes.len() && bytes[pos] != b' ' {
            pos += 1;
        }
        tokens.push((tok_start, pos));
    }

    if tokens.is_empty() {
        return start;
    }

    let tok_str = |idx: usize| -> &str { &clause[tokens[idx].0..tokens[idx].1] };
    let mut last_idx = 0usize;
    let mut saw_ext = token_has_terminal_ext(tok_str(0));
    let mut k = 0usize;

    while k + 1 < tokens.len() {
        let cur = tok_str(k);
        if cur.ends_with(':') {
            break;
        }

        let next = tok_str(k + 1);
        if token_breaks_path(next, kind) {
            break;
        }

        if token_has_terminal_ext(cur) {
            // Allow immediately adjacent separator-bearing continuation (e.g. `E:\My.Dir V2\a.mp4`),
            // while stopping before prose/other tokens after a complete filename (`ses.wav and ...`).
            if has_primary_sep(next, kind) {
                k += 1;
                last_idx = k;
                saw_ext = token_has_terminal_ext(tok_str(k));
                continue;
            }
            break;
        }

        // Look ahead for a separator-bearing segment (even across words like `Docs and Settings\a.mp4`)
        // or a terminal file extension (for spaced filenames like `Gizli Dosya.mp4`).
        let mut found_sep_ahead = false;
        let mut found_ext_ahead = false;
        for j in (k + 1)..tokens.len() {
            let cand = tok_str(j);
            if token_breaks_path(cand, kind) {
                break;
            }
            if has_any_path_sep(cand, kind) {
                found_sep_ahead = true;
                break;
            }
            if token_has_terminal_ext(cand) {
                found_ext_ahead = true;
                break;
            }
            if cand.ends_with(':') {
                break;
            }
        }

        if found_sep_ahead || found_ext_ahead {
            k += 1;
            last_idx = k;
            if token_has_terminal_ext(tok_str(k)) {
                saw_ext = true;
            }
            continue;
        }

        if !saw_ext && !is_trailing_log_stopword(next) {
            k += 1;
            last_idx = k;
            continue;
        }

        break;
    }

    scan_from + tokens[last_idx].1
}

fn redact_unquoted_paths(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    let mut prev: Option<char> = None;

    while i < text.len() {
        if let Some(kind) = match_unquoted_path_start(text, i, prev) {
            let end = scan_unquoted_path_end(text, i, kind, prev);
            let raw = &text[i..end];
            let (clean, trailing) = strip_trailing_punct(raw);
            let replacement = match kind {
                PathKind::UserMarker => format_quoted_user_marker(clean),
                PathKind::WinUser | PathKind::UnixUser => format_user_path_token(clean),
                PathKind::Unc | PathKind::WinDrive | PathKind::UnixSystem => {
                    format_path_token(clean)
                }
            };
            out.push_str(&replacement);
            out.push_str(trailing);
            prev = trailing
                .chars()
                .last()
                .or_else(|| replacement.chars().last());
            i = end;
            continue;
        }

        let Some(ch) = text[i..].chars().next() else {
            break;
        };
        out.push(ch);
        prev = Some(ch);
        i += ch.len_utf8();
    }

    out
}

pub(crate) fn sanitize_line_with_env(input: &str, env: &EnvIdentity) -> String {
    let pats = patterns();
    let mut text = input.replace(['\r', '\n'], " ");

    if let Some(ref re) = pats.url_basic_auth {
        text = re.replace_all(&text, "${1}[REDACTED_SECRET]@").into_owned();
    }
    if let Some(ref re) = pats.bearer_token {
        text = re.replace_all(&text, REDACTED_SECRET).into_owned();
    }
    if let Some(ref re) = pats.kv_secret {
        text = re
            .replace_all(&text, |caps: &Captures<'_>| {
                let key = caps.name("k").map_or("", |m| m.as_str());
                if caps.name("edq").is_some() {
                    format!("{key}\\\"{REDACTED_SECRET}\\\"")
                } else if caps.name("dq").is_some() {
                    format!("{key}\"{REDACTED_SECRET}\"")
                } else if caps.name("sq").is_some() {
                    format!("{key}'{REDACTED_SECRET}'")
                } else {
                    format!("{key}{REDACTED_SECRET}")
                }
            })
            .into_owned();
    }
    if let Some(ref re) = pats.github_token {
        text = re.replace_all(&text, REDACTED_SECRET).into_owned();
    }
    if let Some(ref re) = pats.hf_token {
        text = re
            .replace_all(&text, |caps: &Captures<'_>| {
                let m = caps.get(0).map_or("", |g| g.as_str());
                if is_allowlisted_hf_identifier(m) {
                    m.to_string()
                } else {
                    REDACTED_SECRET.to_string()
                }
            })
            .into_owned();
    }
    if let Some(ref re) = pats.sk_token {
        text = re.replace_all(&text, REDACTED_SECRET).into_owned();
    }
    if let Some(ref re) = pats.google_api_key {
        text = re.replace_all(&text, REDACTED_SECRET).into_owned();
    }

    // Active %USERPROFILE% / $HOME replacement before generic path rules so usernames
    // containing spaces are stripped cleanly without corrupting prefix-sharing profiles.
    for re in &env.profile_paths {
        text = re
            .replace_all(&text, |caps: &Captures<'_>| {
                let d = caps.name("d").map_or("", |m| m.as_str());
                format!("{REDACTED_USER}{d}")
            })
            .into_owned();
    }

    // Quoted paths (preserves spaces inside quoted Windows/POSIX/UNC/<USER> paths).
    if let Some(ref re) = pats.quoted_path {
        text = re
            .replace_all(&text, |caps: &Captures<'_>| {
                let (quote, inner) = if let Some(m) = caps.get(2) {
                    ('"', m.as_str())
                } else if let Some(m) = caps.get(3) {
                    ('\'', m.as_str())
                } else {
                    return String::new();
                };
                let replacement = if is_already_redacted_user_marker(inner) {
                    inner.to_string()
                } else if inner.starts_with("<USER>") {
                    format_quoted_user_marker(inner)
                } else if is_user_profile_path(inner) {
                    format_user_path_token(inner)
                } else {
                    format_path_token(inner)
                };
                format!("{quote}{replacement}{quote}")
            })
            .into_owned();
    }

    // Unquoted Windows, Unix, UNC, drive, and `<USER>\...` paths (including paths with spaces).
    text = redact_unquoted_paths(&text);

    // Redact active OS username occurrences even outside paths, without corrupting
    // already-emitted `<USER>`, `<PATH:...>`, or `[REDACTED_SECRET]` markers.
    for re in &env.usernames {
        text = replace_outside_markers(&text, re);
    }

    truncate_utf8_chars(&text, MAX_LOG_LINE_CHARS)
}

/// Centralized Layer-2 log sanitizer.
/// Redacts active `%USERNAME%`/`%USERPROFILE%`, user home directories, local/UNC paths,
/// and common API/bearer/HF/GitHub secrets, and caps output length to <= 1024 UTF-8 chars.
#[must_use]
pub fn sanitize_line(input: &str) -> String {
    sanitize_line_with_env(input, env_identity())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use proptest::test_runner::TestRunner;

    #[test]
    fn all_sanitizer_regexes_compile() {
        let p = patterns();
        assert!(p.url_basic_auth.is_some());
        assert!(p.bearer_token.is_some());
        assert!(p.kv_secret.is_some());
        assert!(p.github_token.is_some());
        assert!(p.hf_token.is_some());
        assert!(p.sk_token.is_some());
        assert!(p.google_api_key.is_some());
        assert!(p.quoted_path.is_some());
    }

    #[test]
    fn redacts_unquoted_paths_with_spaces_without_leaking_segments() {
        let env = build_env_identity(&[], &[]);

        let line1 = r"event=FAIL path=D:\Media\Project V2\Gizli Dosya.mp4 code=3";
        let out1 = sanitize_line_with_env(line1, &env);
        assert!(!out1.contains("Project"), "leaked dir in: {out1}");
        assert!(!out1.contains("Gizli"), "leaked file in: {out1}");
        assert!(!out1.contains("Dosya"), "leaked file in: {out1}");
        assert!(
            out1.contains("<PATH:ext=.mp4,non_ascii=false>"),
            "missing token: {out1}"
        );
        assert!(out1.contains("code=3"), "lost harmless kv in: {out1}");

        let line2 = r"open C:\Users\Ali Yilmaz\My Documents\kayit.mp4: failed";
        let out2 = sanitize_line_with_env(line2, &env);
        assert!(!out2.contains("Ali"), "leaked user first name in: {out2}");
        assert!(!out2.contains("Yilmaz"), "leaked user last name in: {out2}");
        assert!(!out2.contains("Documents"), "leaked folder in: {out2}");
        assert!(!out2.contains("kayit"), "leaked file in: {out2}");
        assert!(
            out2.contains("<USER>\\<PATH:ext=.mp4,non_ascii=false>"),
            "bad token: {out2}"
        );
        assert!(out2.contains(": failed"), "lost trailing error in: {out2}");

        let line3 = r"copy \\nas\My Share\gizli kayit.wav done";
        let out3 = sanitize_line_with_env(line3, &env);
        assert!(!out3.contains("My Share"), "leaked share in: {out3}");
        assert!(!out3.contains("gizli"), "leaked unc file in: {out3}");
        assert!(!out3.contains("kayit"), "leaked unc file in: {out3}");
        assert!(
            out3.contains("<PATH:ext=.wav,non_ascii=false>"),
            "bad token: {out3}"
        );
        assert!(out3.contains("done"), "lost trailing status in: {out3}");

        let line4 = "read /Users/Ali Yilmaz/My Docs/a.wav failed";
        let out4 = sanitize_line_with_env(line4, &env);
        assert!(!out4.contains("Ali"), "leaked unix user in: {out4}");
        assert!(!out4.contains("Yilmaz"), "leaked unix user in: {out4}");
        assert!(!out4.contains("Docs"), "leaked unix dir in: {out4}");
        assert!(
            out4.contains("<USER>/<PATH:ext=.wav,non_ascii=false>"),
            "bad token: {out4}"
        );
        assert!(out4.contains("failed"), "lost trailing status in: {out4}");

        let line5 = r"stat <USER>\My Documents\secret file.txt code=2";
        let out5 = sanitize_line_with_env(line5, &env);
        assert!(!out5.contains("Documents"), "leaked marker dir in: {out5}");
        assert!(!out5.contains("secret"), "leaked marker file in: {out5}");
        assert!(
            out5.contains("<USER>\\<PATH:ext=.txt,non_ascii=false>"),
            "bad token: {out5}"
        );
        assert!(out5.contains("code=2"), "lost harmless kv in: {out5}");

        let line6 = r"open E:\My.Dir V2\Gizli Dosya.mp4 code=9";
        let out6 = sanitize_line_with_env(line6, &env);
        assert!(
            !out6.contains("My.Dir") && !out6.contains("Gizli"),
            "leaked dot dir path: {out6}"
        );
        assert!(out6.contains("<PATH:ext=.mp4,non_ascii=false>"));
        assert!(out6.contains("code=9"));

        let line7 = r"read D:\Media\Project V2\Gizli Klasor code=4";
        let out7 = sanitize_line_with_env(line7, &env);
        assert!(
            !out7.contains("Project") && !out7.contains("Gizli") && !out7.contains("Klasor"),
            "leaked extless dir: {out7}"
        );
        assert!(out7.contains("code=4"));

        let line8 = "read /tmp/Ali Yilmaz/secret file.wav code=5";
        let out8 = sanitize_line_with_env(line8, &env);
        assert!(
            !out8.contains("Ali") && !out8.contains("secret"),
            "leaked /tmp path: {out8}"
        );
        assert!(out8.contains("<PATH:ext=.wav,non_ascii=false>"));
        assert!(out8.contains("code=5"));

        // Second pass must remain idempotent and never corrupt markers.
        assert_eq!(sanitize_line_with_env(&out2, &env), out2);
        assert_eq!(sanitize_line_with_env(&out5, &env), out5);
    }

    #[test]
    fn redacts_paths_secrets_and_active_user() {
        let env = build_env_identity(
            &[r"C:\Users\Alparslan Orçun".to_string()],
            &["Alparslan Orçun".to_string(), "orcunx".to_string()],
        );
        let sample = concat!(
            r#"opened "C:\Users\Alparslan Orçun\Videolar\özel kayıt.mp4" "#,
            r"from D:\İşler\Türkçe\ses.wav and \\sunucu\paylaşım\gizli.mkv ",
            "for user orcunx with hf_AbCdEf123456 ghp_9999xxxx Bearer my_jwt.token ",
            "sk-live1234567890 https://alice:secret@example.com/file ",
            "setting hf_endpoint_override=ok\ninjected_line"
        );
        let out = sanitize_line_with_env(sample, &env);

        assert!(!out.contains("Alparslan"));
        assert!(!out.contains("Orçun"));
        assert!(!out.contains("orcunx"));
        assert!(!out.contains("özel kayıt"));
        assert!(!out.contains("Türkçe"));
        assert!(!out.contains("paylaşım"));
        assert!(!out.contains("hf_AbCdEf123456"));
        assert!(!out.contains("ghp_9999xxxx"));
        assert!(!out.contains("my_jwt.token"));
        assert!(!out.contains("sk-live1234567890"));
        assert!(!out.contains("alice:secret"));
        assert!(!out.contains('\n'));
        assert!(out.contains("<USER>"));
        assert!(out.contains("<PATH:ext=.mp4,non_ascii=true>"));
        assert!(out.contains("<PATH:ext=.wav,non_ascii=true>"));
        assert!(out.contains("<PATH:ext=.mkv,non_ascii=true>"));
        assert!(out.contains("[REDACTED_SECRET]"));
        assert!(out.contains("hf_endpoint_override=ok"));
    }

    #[test]
    fn active_username_matching_marker_word_does_not_corrupt_markers() {
        let env = build_env_identity(&[], &["user".to_string()]);
        let out = sanitize_line_with_env(r"opened C:\Users\user\video.mp4 as user", &env);
        assert!(out.contains("<USER>"));
        assert!(!out.contains("<<USER>>"));
        assert!(!out.contains("video.mp4"));
    }

    #[test]
    fn truncates_multibyte_turkish_text_safely() {
        let input = "ğüşöçıİĞÜŞÖÇ".repeat(200);
        let out = sanitize_line(&input);
        assert!(out.chars().count() <= MAX_LOG_LINE_CHARS);
        assert!(out.ends_with(TRUNCATED_SUFFIX));
    }

    #[test]
    fn proptest_no_username_path_or_secret_leaks()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut runner = TestRunner::default();
        let user_strat = "[a-zığüşöç]{4,14}";
        let stem_strat = "[a-zğüşöçı]{5,14}";
        let secret_strat = "[A-Za-z0-9]{10,24}";
        let ext_strat = prop_oneof!["mp4", "wav", "mkv", "m4a", "json"];

        let combined = (user_strat, stem_strat, secret_strat, ext_strat);
        runner
            .run(&combined, |(user, stem, secret, ext)| {
                // Skip coincidental collisions with static placeholder markers.
                if ["user", "path", "none", "true", "false"]
                    .iter()
                    .any(|k| user.contains(k) || stem.contains(k))
                {
                    return Ok(());
                }
                let win_user_line = format!(r"open C:\Users\{user}\Desktop\{stem}.{ext}: failed");
                let out1 = sanitize_line(&win_user_line);
                prop_assert!(!out1.contains(&user), "leaked win user in: {out1}");
                prop_assert!(!out1.contains(&stem), "leaked win stem in: {out1}");
                prop_assert!(out1.contains("<USER>"));
                let expected_ext = format!("ext=.{ext}");
                prop_assert!(out1.contains(&expected_ext));

                let unix_line = format!("open /home/{user}/media/{stem}.{ext}");
                let out2 = sanitize_line(&unix_line);
                prop_assert!(!out2.contains(&user), "leaked unix user in: {out2}");
                prop_assert!(!out2.contains(&stem), "leaked unix stem in: {out2}");
                prop_assert!(out2.contains("<USER>"));

                let unc_line = format!(r"copy \\server\share\{stem}.{ext}");
                let out3 = sanitize_line(&unc_line);
                prop_assert!(!out3.contains(&stem), "leaked unc stem in: {out3}");
                prop_assert!(out3.contains("<PATH:ext="));

                let secret_line =
                    format!("hf_{secret} ghp_{secret} gho_{secret} Bearer {secret} sk-{secret}");
                let out4 = sanitize_line(&secret_line);
                prop_assert!(!out4.contains(&secret), "leaked secret in: {out4}");
                prop_assert!(out4.contains("[REDACTED_SECRET]"));
                prop_assert!(out4.chars().count() <= MAX_LOG_LINE_CHARS);

                let long_line = format!("{} hf_{secret}", "ş".repeat(1500));
                let out5 = sanitize_line(&long_line);
                prop_assert!(out5.chars().count() <= MAX_LOG_LINE_CHARS);
                prop_assert!(!out5.contains(&secret));

                // Unquoted paths containing spaces in user, folder, and file names.
                let spaced_win_user = format!(
                    r"event=FAIL path=C:\Users\{user} {stem}\My {stem}\{stem} {user}.{ext} code=3"
                );
                let out6 = sanitize_line(&spaced_win_user);
                prop_assert!(!out6.contains(&user), "leaked spaced win user in: {out6}");
                prop_assert!(!out6.contains(&stem), "leaked spaced win stem in: {out6}");
                prop_assert!(out6.contains("<USER>"));
                prop_assert!(out6.contains(&expected_ext));
                prop_assert!(out6.contains("code=3"));

                let spaced_drive = format!(r"path=E:\Dir {user}\{stem} File.{ext} code=7");
                let out7 = sanitize_line(&spaced_drive);
                prop_assert!(!out7.contains(&user), "leaked spaced drive user in: {out7}");
                prop_assert!(!out7.contains(&stem), "leaked spaced drive stem in: {out7}");
                prop_assert!(out7.contains(&expected_ext));
                prop_assert!(out7.contains("code=7"));

                let spaced_unix =
                    format!("open /Users/{user} {stem}/My Docs/{stem} {user}.{ext} failed");
                let out8 = sanitize_line(&spaced_unix);
                prop_assert!(!out8.contains(&user), "leaked spaced unix user in: {out8}");
                prop_assert!(!out8.contains(&stem), "leaked spaced unix stem in: {out8}");
                prop_assert!(out8.contains("<USER>"));
                prop_assert!(out8.contains(&expected_ext));

                let spaced_unc = format!(r"copy \\nas\My {stem}\{user} {stem}.{ext} done");
                let out9 = sanitize_line(&spaced_unc);
                prop_assert!(!out9.contains(&user), "leaked spaced unc user in: {out9}");
                prop_assert!(!out9.contains(&stem), "leaked spaced unc stem in: {out9}");
                prop_assert!(out9.contains("<PATH:ext="));
                prop_assert!(out9.contains("done"));
                Ok(())
            })
            .map_err(|err| format!("proptest failure: {err}"))?;
        Ok(())
    }

    #[test]
    fn sanitize_line_is_idempotent_for_kv_bearer_and_turkish_paths() {
        let cases = [
            "password=abc",
            "token=xyz",
            "api_key=123",
            "api-key=456",
            "access_token=at_789",
            "client_secret=cs_000",
            "hf_token=hf_abc123",
            "Bearer foo",
            "Bearer [REDACTED_SECRET]",
            "Bearer [REDACTED_SECRET]leaked",
            "password=[REDACTED_SECRET]",
            "password=[REDACTED_SECRET]leaked",
            "password=[redacted_secret]",
            r#"password="MySecret123""#,
            r#"password="My Secret 123""#,
            r#"password="[REDACTED_SECRET]""#,
            r#"password="[REDACTED_SECRET]leaked""#,
            "api_key='gizli_anahtar'",
            "api_key='gizli anahtar'",
            "api_key='[REDACTED_SECRET]'",
            "api_key='[REDACTED_SECRET]leaked'",
            r#"Bearer "token123""#,
            r#"Bearer "tok with spaces""#,
            "Bearer 'tok_abc'",
            r#"Bearer "[REDACTED_SECRET]""#,
            "Bearer '[REDACTED_SECRET]'",
            r#"token="Bearer foo""#,
            r#"token=Bearer "token123""#,
            r#"password="unclosedSecret123 next=ok"#,
            r#"list=[password="abc",done=true]"#,
            "list=[api_key='xyz',done=true]",
            "list=[token=listSecret99,done=true]",
            "list=[password=abc]",
            "token=Bearer foo",
            "https://alice:secret@example.com/?token=abc&api_key=123",
            r"event=FAIL password=abc token=xyz api_key=123 Bearer foo path=C:\Users\Alparslan Orçun\Masaüstü\Gizli Video.mp4 code=3",
            r#"open "C:\Users\Alparslan Orçun\Masaüstü\Gizli Video.mp4" password=abc"#,
            r"copy \\192.168.1.5\Gizli Paylaşım\kayit.wav token=xyz done",
            "stat /Users/orcun/Secret Folder/a.mkv api_key=123 failed",
        ];

        for input in cases {
            let once = sanitize_line(input);
            let twice = sanitize_line(&once);
            let thrice = sanitize_line(&twice);
            assert_eq!(
                twice, once,
                "2nd pass mutated output for `{input}`: `{once}` -> `{twice}`"
            );
            assert_eq!(
                thrice, once,
                "3rd pass mutated output for `{input}`: `{once}` -> `{thrice}`"
            );
            assert!(
                !once.contains("leaked"),
                "leaked secret suffix for `{input}`: `{once}`"
            );
            assert!(
                !once.contains("[REDACTED_SECRET]]") || input.ends_with(']'),
                "corrupted sentinel brackets for `{input}`: `{once}`"
            );
        }
    }

    #[test]
    fn redacts_quoted_kv_and_bearer_secrets_without_breaking_quoted_paths() {
        let env = build_env_identity(&[], &[]);
        let line = concat!(
            r#"password="MySecret123" api_key='gizli_anahtar' "#,
            r#"Bearer "token123" Bearer 'tok_abc' "#,
            r#"open "C:\Users\Ali Yilmaz\My Docs\kayit.mp4" "#,
            r#"alt='C:\Users\Ali Yilmaz\My Docs\ses.wav' done"#
        );
        let once = sanitize_line_with_env(line, &env);
        let twice = sanitize_line_with_env(&once, &env);
        let thrice = sanitize_line_with_env(&twice, &env);

        for secret in [
            "MySecret123",
            "gizli_anahtar",
            "token123",
            "tok_abc",
            "Ali",
            "Yilmaz",
            "kayit.mp4",
            "ses.wav",
        ] {
            assert!(!once.contains(secret), "leaked `{secret}` in: {once}");
        }
        assert!(
            once.contains(r#"password="[REDACTED_SECRET]""#),
            "bad dq password: {once}"
        );
        assert!(
            once.contains("api_key='[REDACTED_SECRET]'"),
            "bad sq api_key: {once}"
        );
        assert!(
            once.contains(r#""<USER>\<PATH:ext=.mp4,non_ascii=false>""#),
            "broke dq path: {once}"
        );
        assert!(
            once.contains(r"'<USER>\<PATH:ext=.wav,non_ascii=false>'"),
            "broke sq path: {once}"
        );
        assert!(!once.contains("]]"), "unexpected double bracket: {once}");
        assert_eq!(twice, once);
        assert_eq!(thrice, once);
    }

    #[test]
    fn profile_prefix_boundary_and_special_filename_chars_do_not_leak() {
        let env = build_env_identity(&[r"C:\Users\Ali".to_string()], &["Ali".to_string()]);
        let out_alice = sanitize_line_with_env(r"open C:\Users\Alice\secret.mp4 failed", &env);
        assert!(
            !out_alice.contains("Alice")
                && !out_alice.contains("secret")
                && !out_alice.contains("ce\\"),
            "prefix-sharing user profile leaked: {out_alice}"
        );
        assert!(
            out_alice.contains(r"<USER>\<PATH:ext=.mp4,non_ascii=false>"),
            "expected full user path redaction: {out_alice}"
        );
        assert!(out_alice.contains("failed"));

        let out_punct = sanitize_line_with_env(
            r"open E:\Videolar\Ali'nin (1) [2026], gizli.mp4 code=7",
            &env,
        );
        for leaked in ["Videolar", "Ali", "nin", "(1)", "2026", "gizli"] {
            assert!(
                !out_punct.contains(leaked),
                "leaked '{leaked}' in: {out_punct}"
            );
        }
        assert!(
            out_punct.contains("<PATH:ext=.mp4,non_ascii=false>"),
            "missing path token: {out_punct}"
        );
        assert!(out_punct.contains("code=7"), "lost kv suffix: {out_punct}");

        // Enclosing brackets and comma-separated key-values stay intact.
        let out_wrap = sanitize_line_with_env(r"list=(D:\Media\a.wav), next=ok", &env);
        assert_eq!(out_wrap, "list=(<PATH:ext=.wav,non_ascii=false>), next=ok");
    }

    #[test]
    fn proptest_idempotency_for_kv_secrets_bearer_and_paths()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut runner = TestRunner::default();
        let key_strat = prop_oneof![
            "password",
            "token",
            "api_key",
            "api-key",
            "access_token",
            "client_secret",
            "hf_token",
        ];
        let val_strat = "[A-Za-z0-9_.-]{1,20}";
        let user_strat = "[a-zığüşöç]{4,10}";
        let stem_strat = "[a-zğüşöçı]{4,10}";

        runner
            .run(
                &(key_strat, val_strat, user_strat, stem_strat),
                |(key, val, user, stem)| {
                    let line = format!(
                        r"{key}={val} Bearer {val} path=C:\Users\{user}\Masaüstü\{stem} klip.mp4 ok"
                    );
                    let once = sanitize_line(&line);
                    let twice = sanitize_line(&once);
                    prop_assert_eq!(&twice, &once, "non-idempotent for `{}`", line);
                    prop_assert!(
                        !once.contains("]]"),
                        "unexpected double bracket in `{}`",
                        once
                    );
                    Ok(())
                },
            )
            .map_err(|err| format!("proptest failure: {err}"))?;
        Ok(())
    }
}
