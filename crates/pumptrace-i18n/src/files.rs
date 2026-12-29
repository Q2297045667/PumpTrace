//! Use the same discovery rules at build time and when loading overrides.
use std::{
    borrow::Cow,
    collections::BTreeMap,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

pub const ENGLISH: &str = "en_us";
pub const MAX_PACKS: usize = 256;
pub const MAX_TOTAL_BYTES: usize = 8 * 1024 * 1024;
const MAX_FILE_BYTES: usize = 256 * 1024;

pub fn normalize(name: &str) -> Cow<'_, str> {
    if name.bytes().any(|c| c == b'-' || c.is_ascii_uppercase()) {
        let mut canonical = name.replace('-', "_");
        canonical.make_ascii_lowercase();
        Cow::Owned(canonical)
    } else {
        Cow::Borrowed(name)
    }
}

pub fn locale(name: &str) -> Result<String, String> {
    let code = normalize(name);
    if !code
        .split('_')
        .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_alphanumeric()))
    {
        return Err(format!("invalid locale {name:?}"));
    }
    Ok(code.into_owned())
}

/// Distinct file names that map to one locale would produce order-dependent translations.
pub fn discover(dir: &Path) -> Result<BTreeMap<String, PathBuf>, String> {
    let io_error = |e: std::io::Error| format!("{}: {e}", dir.display());
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(dir).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let path = entry.path();
        if path
            .extension()
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        if !entry.file_type().map_err(io_error)?.is_file() {
            return Err(format!("{}: expected a regular file", path.display()));
        }
        let code = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let name = locale(code).map_err(|e| format!("{}: {e}", path.display()))?;
        if let Some(first) = files.insert(name.clone(), path.clone()) {
            return Err(format!(
                "{} and {} both define {name}",
                first.display(),
                path.display()
            ));
        }
        if files.len() > MAX_PACKS {
            return Err(format!(
                "{}: more than {MAX_PACKS} language packs",
                dir.display()
            ));
        }
    }
    Ok(files)
}

/// Enforce the limit on the read itself in case the file grows while open.
pub fn read_file(path: &Path, remaining: &mut usize) -> Result<String, String> {
    let mut text = String::new();
    File::open(path)
        .and_then(|f| f.take(MAX_FILE_BYTES as u64 + 1).read_to_string(&mut text))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if text.len() > MAX_FILE_BYTES {
        return Err(format!("{}: file exceeds 256 KiB", path.display()));
    }
    *remaining = remaining
        .checked_sub(text.len())
        .ok_or_else(|| format!("{}: language files exceed 8 MiB", path.display()))?;
    Ok(text)
}
