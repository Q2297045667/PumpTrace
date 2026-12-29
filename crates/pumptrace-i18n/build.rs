#[path = "src/files.rs"]
mod files;

use std::{env, error::Error, fmt::Write, fs, path::Path};

fn main() -> Result<(), Box<dyn Error>> {
    let dir = Path::new("../../assets/lang");
    println!("cargo::rerun-if-changed={}", dir.display());
    println!("cargo::rerun-if-changed=src/files.rs");
    let packs = files::discover(dir)?;
    if !packs.contains_key(files::ENGLISH) {
        return Err("assets/lang/en_us.json is required".into());
    }
    let mut remaining = files::MAX_TOTAL_BYTES;
    let defaults = files::read_file(&dir.join("fallbacks.toml"), &mut remaining)?;
    let mut source = format!("const DEFAULT_RULES: &str = {defaults:?};\n");
    source.push_str("const BUNDLED: &[(&str, &str)] = &[\n");
    for (name, path) in packs {
        let json = files::read_file(&path, &mut remaining)?;
        writeln!(source, "    ({name:?}, {json:?}),")?;
    }
    source.push_str("];\n");
    fs::write(Path::new(&env::var("OUT_DIR")?).join("packs.rs"), source)?;
    Ok(())
}
