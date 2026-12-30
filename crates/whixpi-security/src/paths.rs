use std::path::{Component, Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use whixpi_core::{Result, WhixpiError};

const MAX_OUTPUT_STEM_CHARS: usize = 120;

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
#[cfg(any(windows, test))]
const IO_REPARSE_TAG_CLOUD: u32 = 0x9000_001A;
#[cfg(any(windows, test))]
const IO_REPARSE_TAG_CLOUD_MASK: u32 = 0x0000_F000;

/// Returns `true` ONLY for Microsoft Cloud Files placeholder reparse tags (OneDrive / iCloud /
/// Dropbox Files On-Demand: `IO_REPARSE_TAG_CLOUD..=IO_REPARSE_TAG_CLOUD_F`).
/// Symlinks (`0xA000000C`), NTFS junctions/mount points (`0xA0000003`), and all unknown tags
/// return `false` (fail closed).
#[cfg(any(windows, test))]
#[must_use]
const fn is_allowed_cloud_reparse_tag(tag: u32) -> bool {
    (tag & !IO_REPARSE_TAG_CLOUD_MASK) == IO_REPARSE_TAG_CLOUD
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn query_windows_reparse_tag(path: &Path) -> Option<u32> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    const INVALID_HANDLE_VALUE: isize = -1;

    #[repr(C)]
    struct Win32FindDataW {
        file_attributes: u32,
        creation_time: [u32; 2],
        last_access_time: [u32; 2],
        last_write_time: [u32; 2],
        file_size_high: u32,
        file_size_low: u32,
        reserved0: u32,
        reserved1: u32,
        file_name: [u16; 260],
        alternate_file_name: [u16; 14],
    }

    unsafe extern "system" {
        fn FindFirstFileW(
            lp_file_name: *const u16,
            lp_find_file_data: *mut Win32FindDataW,
        ) -> isize;
        fn FindClose(h_find_file: isize) -> i32;
    }

    let raw = path.to_string_lossy();
    let trimmed = if raw.len() > 3 && (raw.ends_with('\\') || raw.ends_with('/')) {
        raw.trim_end_matches(['\\', '/'])
    } else {
        raw.as_ref()
    };
    let query_str = if trimmed.len() >= 248 && !trimmed.starts_with(r"\\?\") {
        format!(r"\\?\{trimmed}")
    } else {
        trimmed.to_string()
    };
    let wide: Vec<u16> = OsStr::new(&query_str)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut data = Win32FindDataW {
        file_attributes: 0,
        creation_time: [0; 2],
        last_access_time: [0; 2],
        last_write_time: [0; 2],
        file_size_high: 0,
        file_size_low: 0,
        reserved0: 0,
        reserved1: 0,
        file_name: [0; 260],
        alternate_file_name: [0; 14],
    };
    // SAFETY: `wide` is NUL-terminated and `data` is a properly aligned `WIN32_FIND_DATAW` buffer.
    let handle = unsafe { FindFirstFileW(wide.as_ptr(), &mut data) };
    if handle == INVALID_HANDLE_VALUE || handle == 0 {
        return None;
    }
    // SAFETY: `handle` is a valid search handle returned by `FindFirstFileW`.
    unsafe {
        let _ = FindClose(handle);
    }
    if (data.file_attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        Some(data.reserved0)
    } else {
        None
    }
}

struct AuthorizedRoot {
    canonical_path: PathBuf,
    dir: Dir,
    comparable_components: Vec<String>,
    raw_comparable_components: Vec<String>,
}

/// Capability-based filesystem boundary guard backed by `cap-std >= 4.0.3`
/// (`RUSTSEC-2026-0482` patched).
///
/// An empty `allowed_roots` slice fails closed and denies every access with
/// `WhixpiError::PathOutsideAllowedRoots`.
pub struct AllowedRootsGuard {
    roots: Vec<AuthorizedRoot>,
}

impl AllowedRootsGuard {
    /// Opens and validates each configured root directory as a `cap_std::fs::Dir` handle.
    pub fn new(roots: &[String]) -> Result<Self> {
        let mut opened = Vec::with_capacity(roots.len());
        for raw in roots {
            validate_raw_path_syntax(raw, true)?;
            let path = Path::new(raw);
            if !path.is_absolute() {
                return Err(WhixpiError::SecurityViolation(
                    "allowed root must be an absolute path".to_string(),
                ));
            }
            let canonical_path = dunce::canonicalize(path).map_err(|_| {
                WhixpiError::SecurityViolation("allowed root cannot be resolved".to_string())
            })?;
            let meta = std::fs::symlink_metadata(path).map_err(|_| {
                WhixpiError::SecurityViolation("allowed root metadata unavailable".to_string())
            })?;
            if is_symlink_or_reparse_point(path, &meta) {
                return Err(WhixpiError::SecurityViolation(
                    "allowed root must not be a symlink or reparse point".to_string(),
                ));
            }
            if !canonical_path.is_dir() {
                return Err(WhixpiError::SecurityViolation(
                    "allowed root must be an existing directory".to_string(),
                ));
            }
            let dir =
                Dir::open_ambient_dir(&canonical_path, ambient_authority()).map_err(|_| {
                    WhixpiError::SecurityViolation("failed to open allowed root handle".to_string())
                })?;
            let comparable_components = path_comparable_components(&canonical_path);
            let raw_comparable_components = path_comparable_components(path);
            opened.push(AuthorizedRoot {
                canonical_path,
                dir,
                comparable_components,
                raw_comparable_components,
            });
        }
        Ok(Self { roots: opened })
    }

    /// Validates an input file path against configured roots using `cap-std` handle traversal.
    pub fn verify_input_path(&self, path: &Path) -> Result<PathBuf> {
        if self.roots.is_empty() {
            return Err(WhixpiError::PathOutsideAllowedRoots);
        }
        let raw = path
            .to_str()
            .ok_or_else(|| WhixpiError::SecurityViolation("non-UTF-8 path rejected".to_string()))?;
        validate_raw_path_syntax(raw, false)?;

        let mut saw_not_found = false;

        if path.is_absolute() {
            for root in &self.roots {
                if let Some(rel) = strip_root_prefix_for_authorized_root(path, root) {
                    if rel.as_os_str().is_empty() {
                        return Err(WhixpiError::InvalidInput(
                            "input path must point to a file, not a root directory".to_string(),
                        ));
                    }
                    match verify_input_under_root(root, &rel) {
                        Ok(canon) => return Ok(canon),
                        Err(WhixpiError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                            saw_not_found = true;
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
            if saw_not_found {
                return Err(WhixpiError::Io(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "input file not found inside allowed roots",
                )));
            }
            return Err(WhixpiError::PathOutsideAllowedRoots);
        }

        // Relative path: resolve strictly inside an authorized root handle.
        let rel = normalize_relative_path(path)?;
        if rel.as_os_str().is_empty() {
            return Err(WhixpiError::InvalidInput(
                "input path must point to a file".to_string(),
            ));
        }
        for root in &self.roots {
            match verify_input_under_root(root, &rel) {
                Ok(canon) => return Ok(canon),
                Err(WhixpiError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                    saw_not_found = true;
                }
                Err(WhixpiError::PathOutsideAllowedRoots) => {}
                Err(e) => return Err(e),
            }
        }
        if saw_not_found {
            return Err(WhixpiError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "input file not found inside allowed roots",
            )));
        }
        Err(WhixpiError::PathOutsideAllowedRoots)
    }

    /// Validates an output directory path against configured roots using `cap-std` handle traversal.
    /// Existing path segments are checked for symlinks/junctions; clean non-existent child segments
    /// under a verified ancestor are permitted.
    pub fn verify_output_dir(&self, path: &Path) -> Result<PathBuf> {
        if self.roots.is_empty() {
            return Err(WhixpiError::PathOutsideAllowedRoots);
        }
        let raw = path
            .to_str()
            .ok_or_else(|| WhixpiError::SecurityViolation("non-UTF-8 path rejected".to_string()))?;
        validate_raw_path_syntax(raw, true)?;

        if path.is_absolute() {
            for root in &self.roots {
                if let Some(rel) = strip_root_prefix_for_authorized_root(path, root) {
                    return verify_output_dir_under_root(root, &rel);
                }
            }
            return Err(WhixpiError::PathOutsideAllowedRoots);
        }

        let rel = normalize_relative_path(path)?;
        // Reject when multiple roots exist only if ambiguous? Prefer first matching existing root,
        // otherwise first root after syntax validation (fail closed if any ancestor escapes).
        for root in &self.roots {
            if rel.as_os_str().is_empty() {
                return verify_output_dir_under_root(root, &rel);
            }
            let first = rel.components().next();
            if let Some(Component::Normal(seg)) = first
                && root.dir.symlink_metadata(seg).is_ok()
            {
                return verify_output_dir_under_root(root, &rel);
            }
        }
        if let Some(root) = self.roots.first() {
            return verify_output_dir_under_root(root, &rel);
        }
        Err(WhixpiError::PathOutsideAllowedRoots)
    }
}

fn verify_input_under_root(root: &AuthorizedRoot, rel: &Path) -> Result<PathBuf> {
    let segments = extract_normal_segments(rel)?;
    if segments.is_empty() {
        return Err(WhixpiError::PathOutsideAllowedRoots);
    }

    // Walk directory segments via cap-std handles to reject symlinks/junctions/reparse points.
    let mut current_dir = root.dir.try_clone().map_err(|_| {
        WhixpiError::SecurityViolation("failed to duplicate allowed root handle".to_string())
    })?;
    let mut current_path = root.canonical_path.clone();

    if segments.len() > 1 {
        for seg in &segments[..segments.len() - 1] {
            let seg_path = current_path.join(seg);
            let meta = match current_dir.symlink_metadata(seg) {
                Ok(m) => m,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    return Err(WhixpiError::Io(e));
                }
                Err(_) => return Err(WhixpiError::PathOutsideAllowedRoots),
            };
            if is_cap_symlink_or_reparse(&seg_path, &meta) {
                return Err(WhixpiError::PathOutsideAllowedRoots);
            }
            let next_dir = current_dir.open_dir(seg).map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    WhixpiError::Io(e)
                } else {
                    WhixpiError::PathOutsideAllowedRoots
                }
            })?;
            current_dir = next_dir;
            current_path = seg_path;
        }
    }

    let last = &segments[segments.len() - 1];
    let last_path = current_path.join(last);
    let file_meta = match current_dir.symlink_metadata(last) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(WhixpiError::Io(e)),
        Err(_) => return Err(WhixpiError::PathOutsideAllowedRoots),
    };
    if is_cap_symlink_or_reparse(&last_path, &file_meta) {
        return Err(WhixpiError::PathOutsideAllowedRoots);
    }

    // Open through the capability handle itself (TOCTOU-resistant, RUSTSEC-2026-0482 patched).
    let opened = current_dir.open(last).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            WhixpiError::Io(e)
        } else {
            WhixpiError::PathOutsideAllowedRoots
        }
    })?;
    let opened_meta = opened
        .metadata()
        .map_err(|_| WhixpiError::PathOutsideAllowedRoots)?;
    if !opened_meta.is_file() {
        return Err(WhixpiError::InvalidInput(
            "input path is not a regular file".to_string(),
        ));
    }

    // Defense-in-depth canonical confirmation after handle verification.
    let joined = root.canonical_path.join(rel);
    let canon = dunce::canonicalize(&joined).map_err(|_| WhixpiError::PathOutsideAllowedRoots)?;
    if !is_within_comparable_root(&canon, &root.comparable_components) {
        return Err(WhixpiError::PathOutsideAllowedRoots);
    }
    Ok(canon)
}

fn verify_output_dir_under_root(root: &AuthorizedRoot, rel: &Path) -> Result<PathBuf> {
    let joined = if rel.as_os_str().is_empty() {
        root.canonical_path.clone()
    } else {
        let segments = extract_normal_segments(rel)?;
        let mut current_dir = root.dir.try_clone().map_err(|_| {
            WhixpiError::SecurityViolation("failed to duplicate allowed root handle".to_string())
        })?;
        let mut existing_prefix = root.canonical_path.clone();
        let mut missing_tail = PathBuf::new();
        let mut entered_missing = false;

        for seg in &segments {
            if entered_missing {
                missing_tail.push(seg);
                continue;
            }
            let seg_path = existing_prefix.join(seg);
            match current_dir.symlink_metadata(seg) {
                Ok(meta) => {
                    if is_cap_symlink_or_reparse(&seg_path, &meta) {
                        return Err(WhixpiError::PathOutsideAllowedRoots);
                    }
                    if !meta.is_dir() {
                        return Err(WhixpiError::InvalidInput(
                            "output path segment is not a directory".to_string(),
                        ));
                    }
                    current_dir = current_dir
                        .open_dir(seg)
                        .map_err(|_| WhixpiError::PathOutsideAllowedRoots)?;
                    existing_prefix = seg_path;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    entered_missing = true;
                    missing_tail.push(seg);
                }
                Err(_) => return Err(WhixpiError::PathOutsideAllowedRoots),
            }
        }

        let canon_existing = dunce::canonicalize(&existing_prefix)
            .map_err(|_| WhixpiError::PathOutsideAllowedRoots)?;
        if !is_within_comparable_root(&canon_existing, &root.comparable_components) {
            return Err(WhixpiError::PathOutsideAllowedRoots);
        }
        if missing_tail.as_os_str().is_empty() {
            canon_existing
        } else {
            canon_existing.join(missing_tail)
        }
    };

    if rel.as_os_str().is_empty() {
        let canon =
            dunce::canonicalize(&joined).map_err(|_| WhixpiError::PathOutsideAllowedRoots)?;
        if !is_within_comparable_root(&canon, &root.comparable_components) {
            return Err(WhixpiError::PathOutsideAllowedRoots);
        }
        return Ok(canon);
    }

    if !is_within_comparable_root(&joined, &root.comparable_components) {
        return Err(WhixpiError::PathOutsideAllowedRoots);
    }
    Ok(joined)
}

/// Validates a raw path string for traversal, NUL/control bytes, Win32 device/UNC prefixes,
/// NTFS Alternate Data Streams (`:`), trailing dots/spaces, and reserved Windows device names.
fn validate_raw_path_syntax(raw: &str, allow_trailing_sep: bool) -> Result<()> {
    if raw.is_empty() {
        return Err(WhixpiError::SecurityViolation(
            "empty path rejected".to_string(),
        ));
    }
    if raw.contains('\0') {
        return Err(WhixpiError::SecurityViolation(
            "NUL byte in path rejected".to_string(),
        ));
    }
    if raw.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err(WhixpiError::SecurityViolation(
            "control character in path rejected".to_string(),
        ));
    }

    // Reject Win32 extended/device/UNC prefixes (`\\?\`, `\\.\`, `\\server\share`),
    // including mixed-slash variants (`/\server\share`, `\/.\pipe\x`).
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && matches!(bytes[0], b'\\' | b'/') && matches!(bytes[1], b'\\' | b'/') {
        return Err(WhixpiError::SecurityViolation(
            "UNC or Win32 device namespace path rejected".to_string(),
        ));
    }
    for comp in Path::new(raw).components() {
        if let Component::Prefix(prefix) = comp {
            use std::path::Prefix;
            if !matches!(prefix.kind(), Prefix::Disk(_)) {
                return Err(WhixpiError::SecurityViolation(
                    "UNC or Win32 device namespace path rejected".to_string(),
                ));
            }
        }
    }

    // Allow drive letter colon ONLY at position 1 when followed by `\` or `/` (or end for dir).
    let tail = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        if bytes.len() >= 3 && (bytes[2] == b'\\' || bytes[2] == b'/') {
            &raw[3..]
        } else if allow_trailing_sep && bytes.len() == 2 {
            ""
        } else {
            return Err(WhixpiError::SecurityViolation(
                "drive-relative path rejected".to_string(),
            ));
        }
    } else {
        raw
    };

    // Reject any remaining `:` (NTFS Alternate Data Streams, e.g. `file.mp4:hidden`).
    if tail.contains(':') {
        return Err(WhixpiError::SecurityViolation(
            "NTFS Alternate Data Stream or unexpected colon rejected".to_string(),
        ));
    }

    if !allow_trailing_sep && (tail.ends_with('/') || tail.ends_with('\\')) {
        return Err(WhixpiError::SecurityViolation(
            "trailing path separator rejected for input file".to_string(),
        ));
    }

    for seg in tail.split(['/', '\\']) {
        if seg.is_empty() {
            continue;
        }
        if seg == ".." {
            return Err(WhixpiError::SecurityViolation(
                "parent directory traversal (..) rejected".to_string(),
            ));
        }
        if seg
            .chars()
            .any(|c| matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
        {
            return Err(WhixpiError::SecurityViolation(
                "invalid Windows filename character rejected".to_string(),
            ));
        }
        if seg != "." && (seg.ends_with(' ') || seg.ends_with('.')) {
            return Err(WhixpiError::SecurityViolation(
                "trailing dot or space in path segment rejected".to_string(),
            ));
        }
        if is_reserved_windows_name(seg) {
            return Err(WhixpiError::SecurityViolation(
                "reserved Windows device name rejected".to_string(),
            ));
        }
    }

    Ok(())
}

/// Checks whether a filename or path segment matches a reserved Windows DOS device name,
/// including extensions (`CON.txt`) and ISO/IEC 8859-1 superscript digits (`COM¹`, `LPT³`).
#[must_use]
pub fn is_reserved_windows_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or("").trim_end();
    let upper = stem.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM0"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT0"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        return true;
    }

    // Match COM¹/²/³ and LPT¹/²/³ strictly (4 chars: 3-letter prefix + superscript 1/2/3).
    let mut chars = stem.chars();
    let prefix: String = chars.by_ref().take(3).collect();
    let prefix_upper = prefix.to_ascii_uppercase();
    if (prefix_upper == "COM" || prefix_upper == "LPT")
        && let Some(sup) = chars.next()
        && matches!(sup, '\u{00B9}' | '\u{00B2}' | '\u{00B3}')
        && chars.next().is_none()
    {
        return true;
    }

    false
}

/// Sanitizes an arbitrary string into a safe single-component filename stem for Windows/POSIX.
/// Strips path separators, `..`, invalid characters, trailing dots/spaces, and neutralizes
/// reserved Windows device names while preserving Turkish Unicode characters.
pub fn sanitize_output_stem(raw: &str) -> Result<String> {
    if raw.contains('\0') {
        return Err(WhixpiError::InvalidInput(
            "output stem must not contain NUL bytes".to_string(),
        ));
    }

    let mut replaced = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
            replaced.push('_');
        } else {
            replaced.push(ch);
        }
    }

    // Remove all `..` sequences iteratively so traversal tokens cannot survive cleanup.
    let mut cleaned = replaced;
    while cleaned.contains("..") {
        cleaned = cleaned.replace("..", "_");
    }

    // Collapse runs of underscores or whitespace.
    let mut collapsed = String::with_capacity(cleaned.len());
    let mut prev_underscore = false;
    let mut prev_space = false;
    for ch in cleaned.chars() {
        if ch == '_' {
            if !prev_underscore {
                collapsed.push('_');
            }
            prev_underscore = true;
            prev_space = false;
        } else if ch.is_whitespace() {
            if !prev_space {
                collapsed.push(' ');
            }
            prev_space = true;
            prev_underscore = false;
        } else {
            collapsed.push(ch);
            prev_underscore = false;
            prev_space = false;
        }
    }

    let trimmed = collapsed.trim_matches(|c: char| c == '.' || c == ' ' || c == '_');
    if trimmed.is_empty() {
        return Err(WhixpiError::InvalidInput(
            "output stem is empty after sanitization".to_string(),
        ));
    }

    let truncated: String = trimmed.chars().take(MAX_OUTPUT_STEM_CHARS).collect();
    let final_stem = truncated.trim_end_matches(['.', ' ']);
    if final_stem.is_empty() {
        return Err(WhixpiError::InvalidInput(
            "output stem is empty after sanitization".to_string(),
        ));
    }

    if is_reserved_windows_name(final_stem) {
        Ok(format!("_{final_stem}"))
    } else {
        Ok(final_stem.to_string())
    }
}

fn normalize_relative_path(path: &Path) -> Result<PathBuf> {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => out.push(seg),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(WhixpiError::SecurityViolation(
                    "invalid path component in relative path".to_string(),
                ));
            }
        }
    }
    Ok(out)
}

fn extract_normal_segments(rel: &Path) -> Result<Vec<std::ffi::OsString>> {
    let mut segs = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => segs.push(seg.to_os_string()),
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(WhixpiError::SecurityViolation(
                    "unexpected non-normal path component".to_string(),
                ));
            }
        }
    }
    Ok(segs)
}

fn normalize_comparable_component(c: Component<'_>) -> Option<String> {
    match c {
        Component::CurDir => None,
        Component::Prefix(prefix) => {
            use std::path::Prefix;
            match prefix.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                    Some(format!("{}:", char::from(d).to_ascii_lowercase()))
                }
                _ => {
                    let s = c.as_os_str().to_string_lossy();
                    if cfg!(windows) {
                        Some(s.to_lowercase())
                    } else {
                        Some(s.into_owned())
                    }
                }
            }
        }
        _ => {
            let s = c.as_os_str().to_string_lossy();
            if cfg!(windows) {
                Some(s.to_lowercase())
            } else {
                Some(s.into_owned())
            }
        }
    }
}

fn path_comparable_components(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(normalize_comparable_component)
        .collect()
}

fn strip_root_prefix(candidate: &Path, root_components: &[String]) -> Option<PathBuf> {
    let cand_raw: Vec<Component<'_>> = candidate
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect();
    if cand_raw.len() < root_components.len() {
        return None;
    }
    for (cand_comp, root_comp) in cand_raw.iter().zip(root_components.iter()) {
        let norm = normalize_comparable_component(*cand_comp)?;
        if norm != *root_comp {
            return None;
        }
    }
    let mut rel = PathBuf::new();
    for comp in &cand_raw[root_components.len()..] {
        rel.push(comp.as_os_str());
    }
    Some(rel)
}

fn strip_root_prefix_for_authorized_root(
    candidate: &Path,
    root: &AuthorizedRoot,
) -> Option<PathBuf> {
    if let Some(rel) = strip_root_prefix(candidate, &root.comparable_components) {
        return Some(rel);
    }
    if let Some(rel) = strip_root_prefix(candidate, &root.raw_comparable_components) {
        return Some(rel);
    }

    // Handle asymmetric root aliases (e.g. Windows 8.3 short path `C:\Users\RUNNER~1\...`
    // against canonical `C:\Users\runneradmin\...`) strictly at the root-depth prefix.
    // The relative tail inside the root is NEVER canonicalized here so every symlink/junction
    // inside the root is still caught by `cap-std` traversal.
    let cand_raw: Vec<Component<'_>> = candidate
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect();
    if cand_raw.len() < root.comparable_components.len() {
        return None;
    }
    let mut prefix = PathBuf::new();
    for comp in &cand_raw[..root.comparable_components.len()] {
        prefix.push(comp.as_os_str());
    }
    let prefix_meta = std::fs::symlink_metadata(&prefix).ok()?;
    if is_symlink_or_reparse_point(&prefix, &prefix_meta) {
        return None;
    }
    let prefix_canon = dunce::canonicalize(&prefix).ok()?;
    if path_comparable_components(&prefix_canon) != root.comparable_components {
        return None;
    }
    let mut rel = PathBuf::new();
    for comp in &cand_raw[root.comparable_components.len()..] {
        rel.push(comp.as_os_str());
    }
    Some(rel)
}

fn is_within_comparable_root(candidate: &Path, root_components: &[String]) -> bool {
    strip_root_prefix(candidate, root_components).is_some()
}

fn is_symlink_or_reparse_point(path: &Path, meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_type().is_symlink() {
            return true;
        }
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return !query_windows_reparse_tag(path).is_some_and(is_allowed_cloud_reparse_tag);
        }
        false
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        meta.file_type().is_symlink()
    }
}

fn is_cap_symlink_or_reparse(path: &Path, meta: &cap_std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use cap_std::fs::MetadataExt;
        if meta.file_type().is_symlink() {
            return true;
        }
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return !query_windows_reparse_tag(path).is_some_and(is_allowed_cloud_reparse_tag);
        }
        false
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        meta.file_type().is_symlink()
    }
}

#[cfg(test)]
mod f1_security_tests {
    use super::*;

    #[test]
    fn mixed_slash_unc_and_device_namespace_paths_are_rejected() {
        for bad in [
            r"/\192.168.1.5\share\a.mp4",
            r"\/.\pipe\x",
            r"\/192.168.1.5/share/a.mp4",
            r"/\?\C:\Windows\win.ini",
        ] {
            let err = validate_raw_path_syntax(bad, false);
            assert!(
                matches!(err, Err(WhixpiError::SecurityViolation(_))),
                "expected SecurityViolation for {bad}, got {err:?}"
            );
        }
    }

    #[test]
    fn cloud_reparse_tags_are_distinguished_from_symlinks_and_junctions() {
        assert!(is_allowed_cloud_reparse_tag(0x9000_001A)); // IO_REPARSE_TAG_CLOUD
        assert!(is_allowed_cloud_reparse_tag(0x9000_101A)); // IO_REPARSE_TAG_CLOUD_1
        assert!(is_allowed_cloud_reparse_tag(0x9000_601A)); // IO_REPARSE_TAG_CLOUD_6
        assert!(is_allowed_cloud_reparse_tag(0x9000_F01A)); // IO_REPARSE_TAG_CLOUD_F

        assert!(!is_allowed_cloud_reparse_tag(0xA000_000C)); // IO_REPARSE_TAG_SYMLINK
        assert!(!is_allowed_cloud_reparse_tag(0xA000_0003)); // IO_REPARSE_TAG_MOUNT_POINT (junction)
        assert!(!is_allowed_cloud_reparse_tag(0x8000_001B)); // IO_REPARSE_TAG_APPEXECLINK
        assert!(!is_allowed_cloud_reparse_tag(0x0000_0000));
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_disk_prefix_matches_standard_disk_root_for_long_paths() {
        let root_components = path_comparable_components(Path::new(r"C:\Users\Demo\Media"));
        let long_candidate = Path::new(r"\\?\c:\Users\Demo\Media\sub\deep_file.mp4");
        let rel = strip_root_prefix(long_candidate, &root_components);
        assert_eq!(rel, Some(PathBuf::from(r"sub\deep_file.mp4")));
        assert!(is_within_comparable_root(long_candidate, &root_components));

        let other_drive = Path::new(r"\\?\D:\Users\Demo\Media\sub\deep_file.mp4");
        assert!(!is_within_comparable_root(other_drive, &root_components));
    }

    #[cfg(windows)]
    #[allow(unsafe_code)]
    #[test]
    fn windows_short_path_and_canonical_root_interoperate_safely()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        use std::ffi::{OsStr, OsString};
        use std::os::windows::ffi::{OsStrExt, OsStringExt};

        unsafe extern "system" {
            fn GetShortPathNameW(
                lpsz_long_path: *const u16,
                lpsz_short_path: *mut u16,
                cch_buffer: u32,
            ) -> u32;
        }

        let base = tempfile::tempdir()?;
        let long_root = base.path().join("Long Allowed Folder Name");
        std::fs::create_dir_all(&long_root)?;
        let media = long_root.join("sample.wav");
        std::fs::write(&media, b"RIFF")?;
        let out_sub = long_root.join("out_dir");

        let wide: Vec<u16> = OsStr::new(long_root.as_os_str())
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let needed = unsafe { GetShortPathNameW(wide.as_ptr(), std::ptr::null_mut(), 0) };
        let short_root = if needed > 1 {
            let mut buf = vec![0u16; needed as usize];
            let written = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), needed) };
            if written > 0 && (written as usize) < buf.len() {
                buf.truncate(written as usize);
                PathBuf::from(OsString::from_wide(&buf))
            } else {
                long_root.clone()
            }
        } else {
            long_root.clone()
        };

        // 1. Guard configured with short root accepts both short-path and long-path inputs/outputs.
        let guard_short = AllowedRootsGuard::new(&[short_root.to_string_lossy().into_owned()])?;
        assert!(
            guard_short
                .verify_input_path(&short_root.join("sample.wav"))
                .is_ok()
        );
        assert!(guard_short.verify_input_path(&media).is_ok());
        assert!(
            guard_short
                .verify_output_dir(&short_root.join("out_dir"))
                .is_ok()
        );
        assert!(guard_short.verify_output_dir(&out_sub).is_ok());

        // 2. Guard configured with canonical long root also accepts short-path inputs/outputs.
        let canon_root = dunce::canonicalize(&long_root)?;
        let guard_long = AllowedRootsGuard::new(&[canon_root.to_string_lossy().into_owned()])?;
        assert!(
            guard_long
                .verify_input_path(&short_root.join("sample.wav"))
                .is_ok()
        );
        assert!(
            guard_long
                .verify_output_dir(&short_root.join("out_dir"))
                .is_ok()
        );

        // 3. Outside file remains rejected under both guards.
        let outside = base.path().join("outside.wav");
        std::fs::write(&outside, b"RIFF")?;
        assert!(matches!(
            guard_short.verify_input_path(&outside),
            Err(WhixpiError::PathOutsideAllowedRoots)
        ));
        assert!(matches!(
            guard_long.verify_input_path(&outside),
            Err(WhixpiError::PathOutsideAllowedRoots)
        ));
        Ok(())
    }
}
