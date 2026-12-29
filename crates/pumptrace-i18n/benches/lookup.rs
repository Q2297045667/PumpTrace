//! Measure in-memory rendering of PumpTrace messages on the native target.
use pumptrace_i18n::Catalog;
use std::{error::Error, hint::black_box, path::Path, time::Instant};

const ITERATIONS: u32 = 200_000;

fn measure<T>(label: &str, mut run: impl FnMut() -> T) {
    for _ in 0..10_000 {
        black_box(run());
    }
    let mut samples: [_; 9] = std::array::from_fn(|_| {
        let start = Instant::now();
        for _ in 0..ITERATIONS {
            black_box(run());
        }
        start.elapsed()
    });
    samples.sort_unstable();
    let ns = samples[samples.len() / 2].as_secs_f64() * 1e9 / f64::from(ITERATIONS);
    println!("{label:32} {ns:8.2} ns/op");
}

fn main() -> Result<(), Box<dyn Error>> {
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    let catalog = Catalog::load(&data, false)?;
    let args = [
        ("version", "0.1.0"),
        ("database", "SQLite"),
        ("count", "250"),
        ("pending", "2"),
        ("lost", "0"),
        ("queued", "1"),
        ("offline", "0"),
    ];
    measure("catalog / status", || {
        catalog.text(
            Some(black_box("zh_cn")),
            black_box("status"),
            black_box(&args),
        )
    });
    measure("catalog / exact", || {
        catalog.text(Some(black_box("zh_cn")), black_box("empty"), &[])
    });
    measure("catalog / family", || {
        catalog.text(Some(black_box("zh-hk")), black_box("empty"), &[])
    });
    measure("catalog / default", || {
        catalog.text(Some(black_box("fr_ca")), black_box("empty"), &[])
    });
    Ok(())
}
