#![cfg(not(target_family = "wasm"))]

use pumptrace_i18n::{Catalog, Color, Part};
use std::{borrow::Cow, error::Error, fs};

type Result = std::result::Result<(), Box<dyn Error>>;

#[test]
fn seed_keeps_existing_overrides_and_deleting_them_restores_bundled_text() -> Result {
    let data = tempfile::tempdir()?;
    let dir = data.path().join("lang");
    fs::create_dir(&dir)?;
    let file = dir.join("ZH-cn.JSON");
    let custom = r#"{"Inventory.Done":"更新 {name}"}"#;
    fs::write(&file, custom)?;
    let installed = Catalog::load(data.path(), true)?;
    assert!(installed.pack_count() >= 2);
    assert_eq!(fs::read_to_string(&file)?, custom);
    assert!(!dir.join("zh_cn.json").exists());
    assert!(dir.join("fallbacks.toml").is_file());
    assert!(dir.join("en_us.json").is_file());
    let args = [("name", "Alex")];
    assert_eq!(installed.text(None, "inventory.done", &args), "更新 Alex");
    assert_eq!(
        installed.text(Some("zh-HK"), "INVENTORY.DONE", &args),
        "更新 Alex"
    );
    assert_eq!(
        installed.text(Some("zh-TW"), "denied", &[]),
        "你没有权限执行此操作。"
    );
    assert_eq!(
        installed.text(Some("en_AU"), "empty", &[]),
        "No matching entries."
    );
    assert_eq!(
        installed.locales(Some("ZH-HK")).collect::<Vec<_>>(),
        ["zh_hk", "zh", "zh_cn", "en_us"]
    );
    fs::remove_file(file)?;
    let fresh = Catalog::load(data.path(), false)?;
    assert!(!dir.join("zh_cn.json").exists());
    assert_eq!(
        fresh.text(None, "inventory.done", &args),
        "已更新 Alex 的物品并记录变更。"
    );
    assert_eq!(installed.text(None, "inventory.done", &args), "更新 Alex");
    Ok(())
}

#[test]
fn per_key_fallback_respects_the_client_language_switch() -> Result {
    let data = tempfile::tempdir()?;
    let dir = data.path().join("lang");
    fs::create_dir(&dir)?;
    let rules = dir.join("fallbacks.toml");
    fs::write(&rules, "default='es'\n[families]\nFR='fr-FR'")?;
    fs::write(dir.join("fr-CA.json"), r#"{"empty":"local"}"#)?;
    fs::write(
        dir.join("fr.json"),
        r#"{"empty":"generic","denied":"generic"}"#,
    )?;
    fs::write(
        dir.join("fr_fr.json"),
        r#"{"denied":"family","busy":"family"}"#,
    )?;
    fs::write(
        dir.join("es.json"),
        r#"{"busy":"server","player":"server"}"#,
    )?;
    let catalog = Catalog::load(data.path(), false)?;
    for (key, expected) in [
        ("empty", "local"),
        ("denied", "generic"),
        ("busy", "family"),
        ("player", "server"),
        ("inspect.off", "Inspection off."),
        ("unknown", "unknown"),
    ] {
        assert_eq!(catalog.text(Some("FR_ca"), key, &[]), expected);
    }
    assert_eq!(catalog.text(None, "BUSY", &[]), "server");
    fs::write(rules, "default='es'\nclient_language=false")?;
    let disabled = Catalog::load(data.path(), false)?;
    assert_eq!(disabled.text(Some("fr_ca"), "busy", &[]), "server");
    assert_eq!(
        disabled.locales(Some("fr_ca")).collect::<Vec<_>>(),
        ["es", "en_us"]
    );
    Ok(())
}

#[test]
fn template_arguments_cannot_inject_colors_tags_or_other_placeholders() -> Result {
    let data = tempfile::tempdir()?;
    let dir = data.path().join("lang");
    fs::create_dir(&dir)?;
    fs::write(
        dir.join("fallbacks.toml"),
        "default='en_us'\nprefix='PT'\n[colors]\nbrand='B'",
    )?;
    fs::write(
        dir.join("en_us.json"),
        r#"{"confirm":"[P]&{brand}{seconds}&#12aB34<lang:key.jump> <keybind:key.jump>&r{token} {seconds}"}"#,
    )?;
    let catalog = Catalog::load(data.path(), false)?;
    let template = catalog.message(None, "confirm").ok_or("missing confirm")?;
    let value = "&c{token}<lang:evil>";
    let args = [("seconds", value), ("token", "1234")];
    assert_eq!(
        template.render(&args),
        "PT&B&c{token}<lang:evil>&#12aB34<lang:key.jump> <keybind:key.jump>&r1234 &c{token}<lang:evil>"
    );
    let parts: Vec<_> = template
        .parts(&args)
        .filter(|p| !matches!(p, Part::Literal("")))
        .collect();
    assert_eq!(
        parts,
        [
            Part::Literal("PT"),
            Part::Color(Some(Color::Palette(11))),
            Part::Argument(value),
            Part::Color(Some(Color::Rgb([18, 171, 52]))),
            Part::Translate("key.jump"),
            Part::Literal(" "),
            Part::Keybind("key.jump"),
            Part::Color(None),
            Part::Argument("1234"),
            Part::Literal(" "),
            Part::Argument(value)
        ]
    );
    assert!(matches!(
        catalog.text(None, "denied", &[]),
        Cow::Borrowed(_)
    ));
    Ok(())
}

#[test]
fn rejects_malformed_or_ambiguous_overrides_before_seeding() -> Result {
    let data = tempfile::tempdir()?;
    let dir = data.path().join("lang");
    fs::create_dir(&dir)?;
    for (name, contents) in [
        ("de.json", r#"{"denied":"a","DENIED":"b"}"#),
        ("de.json", r#"{"inventory.done":"{typo}"}"#),
        ("en_us.json", r#"{"inventory.done":"no argument"}"#),
        ("de.json", r#"{"busy":"{unfinished"}"#),
        ("de.json", r#"{"busy":"&{undefined}"}"#),
        ("fallbacks.toml", "default='en_us'\nprefix='{name}'"),
        ("fallbacks.toml", "client_language=false"),
        ("fallbacks.toml", "default='missing'"),
        (
            "fallbacks.toml",
            "default='en_us'\n[families]\nzh='missing'",
        ),
        ("fallbacks.toml", "default='en_us'\n[colors]\nbrand='z'"),
    ] {
        let file = dir.join(name);
        fs::write(&file, contents)?;
        let error = Catalog::load(data.path(), true)
            .err()
            .ok_or("invalid override accepted")?;
        assert!(error.contains(name), "{error}");
        assert_eq!(fs::read_to_string(&file)?, contents);
        fs::remove_file(file)?;
        assert_eq!(fs::read_dir(&dir)?.count(), 0);
    }
    fs::write(dir.join("fr-CA.json"), "{}")?;
    fs::write(dir.join("fr_ca.json"), "{}")?;
    assert!(Catalog::load(data.path(), true).is_err());
    Ok(())
}

#[test]
fn enforces_limits_on_file_size_and_expanded_templates() -> Result {
    let data = tempfile::tempdir()?;
    let dir = data.path().join("lang");
    fs::create_dir(&dir)?;
    let file = dir.join("es.json");
    fs::write(&file, format!("{{}}{}", " ".repeat(256 * 1024)))?;
    assert!(Catalog::load(data.path(), false).is_err());
    fs::write(
        dir.join("fallbacks.toml"),
        format!("default='en_us'\nprefix='{}'", "x".repeat(128)),
    )?;
    fs::write(&file, format!(r#"{{"busy":"{}"}}"#, "[P]".repeat(128)))?;
    Catalog::load(data.path(), false)?;
    fs::write(file, format!(r#"{{"busy":"{}"}}"#, "[P]".repeat(129)))?;
    assert!(Catalog::load(data.path(), false).is_err());
    Ok(())
}
