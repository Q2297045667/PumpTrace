//! Opt-in TCP tests use session-local temporary tables only.
//! Set PUMPTRACE_TEST_{MYSQL|POSTGRES}_{HOST,PORT,DATABASE,USERNAME,PASSWORD}.
//! For a private TLS endpoint, also set the corresponding CA_PEM to the PEM contents.
use anyhow::{Context, Result};
use pumptrace_storage::{Config, Connection, Kind, Value};
use std::env;

#[test]
#[ignore = "requires a MySQL test server"]
fn mysql() -> Result<()> {
    exercise(Kind::MySql, "MYSQL")
}

#[test]
#[ignore = "requires a PostgreSQL test server"]
fn postgres() -> Result<()> {
    exercise(Kind::Postgres, "POSTGRES")
}

fn exercise(kind: Kind, backend: &str) -> Result<()> {
    let read = |suffix: &str| {
        let key = format!("PUMPTRACE_TEST_{backend}_{suffix}");
        env::var(&key).with_context(|| format!("set {key} to run this test"))
    };
    let ca_pem = env::var(format!("PUMPTRACE_TEST_{backend}_CA_PEM"))
        .ok()
        .map(String::into_bytes);
    let mut db = Connection::open(Config {
        kind,
        host: read("HOST")?,
        port: read("PORT")?.parse()?,
        database: read("DATABASE")?,
        username: read("USERNAME")?,
        password: read("PASSWORD")?,
        tls: ca_pem.is_some(),
        ca_pem,
        timeout_ms: 5000,
    })?;
    db.execute(
        "CREATE TEMPORARY TABLE trace_transport(id BIGINT PRIMARY KEY, data TEXT, extra BIGINT)",
        &[],
    )?;

    let payload = "'? 雪 🌱 \\ \"".repeat(2048);
    let insert = "INSERT INTO trace_transport VALUES (?2, ?1, ?)";
    let params = [
        Value::Text(payload.clone()),
        Value::Int(i64::MIN),
        Value::Null,
    ];
    db.begin()?;
    assert_eq!(db.execute(insert, &params)?, 1);
    db.rollback()?;
    assert!(db.query("SELECT id FROM trace_transport", &[])?.is_empty());

    db.begin()?;
    assert_eq!(db.execute(insert, &params)?, 1);
    db.commit()?;
    let row = vec![Some(i64::MIN.to_string()), Some(payload), None];
    for sql in [
        "SELECT id,data,extra FROM trace_transport",
        "SELECT id,data,extra FROM trace_transport WHERE id=?1 OR extra=?1",
    ] {
        let filter = if sql.contains('?') {
            &params[1..2]
        } else {
            &[]
        };
        assert_eq!(db.query(sql, filter)?, std::slice::from_ref(&row));
    }
    // A batch has many more parameters than the per-row result column limit.
    let placeholders = ["(?, ?, ?)"; 128].join(",");
    let batch: Vec<_> = (0..128)
        .flat_map(|id| [Value::Int(id), Value::Text("物品".to_owned()), Value::Null])
        .collect();
    let sql = format!("INSERT INTO trace_transport VALUES {placeholders}");
    assert_eq!(db.execute(&sql, &batch)?, 128);
    assert_eq!(
        db.execute(
            "UPDATE trace_transport SET extra=? WHERE id>=?",
            &[Value::Int(42), Value::Int(0)]
        )?,
        128
    );
    let rows = db.query(
        "SELECT data FROM trace_transport WHERE extra=?",
        &[Value::Int(42)],
    )?;
    assert_eq!(rows.len(), 128);
    assert!(rows.iter().all(|r| r[0].as_deref() == Some("物品")));

    let lookup = "SELECT id FROM trace_transport WHERE id=?";
    for id in [1, 2, 42, 1] {
        assert_eq!(
            db.query(lookup, &[Value::Int(id)])?,
            [vec![Some(id.to_string())]]
        );
    }
    if kind == Kind::Postgres {
        let prepared = db.query(
            "SELECT count(*) FROM pg_prepared_statements
             WHERE statement='SELECT id FROM trace_transport WHERE id=$1'",
            &[],
        )?;
        assert_eq!(prepared, [vec![Some("1".to_owned())]]);
    }

    // Churn both caches, then bind a previously evicted shape again.
    for id in 0..40 {
        let sql = format!("SELECT ?1 + {id} WHERE ?1={id}");
        assert_eq!(
            db.query(&sql, &[Value::Int(id)])?,
            [vec![Some((id * 2).to_string())]]
        );
    }

    assert_eq!(
        db.query(lookup, &[Value::Int(3)])?,
        [vec![Some("3".to_owned())]]
    );
    let stable = "SELECT ?1+0 WHERE ?1=42";
    assert_eq!(
        db.query(stable, &[Value::Int(42)])?,
        [vec![Some("42".to_owned())]]
    );
    db.begin()?;
    assert!(db.execute(insert, &params).is_err());
    assert!(db.query("SELECT 1", &[]).is_err());
    assert!(db.commit().is_err());
    db.rollback()?;
    assert_eq!(
        db.query(stable, &[Value::Int(42)])?,
        [vec![Some("42".to_owned())]]
    );
    assert_eq!(db.query("SELECT 1", &[])?, [vec![Some("1".to_owned())]]);
    Ok(())
}
