//! SQLite access. Rows come back as JSON objects; columns ending in `_json` are parsed and lose the suffix.
use crate::error::{Error, Result};
use rusqlite::{types::ValueRef, Connection, ToSql};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// Ordered list of migrations. Only ever append.
const MIGRATIONS: &[&str] = &[include_str!("schema.sql"), include_str!("schema2.sql")];

#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
    pub path: PathBuf,
}

pub type P<'a> = &'a [&'a dyn ToSql];

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(p) = path.parent() { std::fs::create_dir_all(p)?; }
        let existed = path.exists();
        let conn = Connection::open(path)?;
        setup(&conn)?;
        let v = version(&conn)?;
        if v > MIGRATIONS.len() {
            return Err(Error::permanent("newer_data", "This data was created by a newer version of Clipflow.")
                .hint("Install the latest version of Clipflow, then open it again."));
        }
        if existed && v < MIGRATIONS.len() && v > 0 {
            let bak = path.with_file_name(format!("before-update-v{v}-{}.db", crate::util::now()));
            let mut dst = Connection::open(&bak)?;
            rusqlite::backup::Backup::new(&conn, &mut dst)?.run_to_completion(200, Duration::from_millis(5), None)?;
        }
        migrate(&conn)?;
        Ok(Self { conn: Arc::new(Mutex::new(conn)), path: path.into() })
    }

    pub fn lock(&self) -> MutexGuard<'_, Connection> { self.conn.lock().unwrap_or_else(|p| p.into_inner()) }

    pub fn all(&self, sql: &str, p: P) -> Result<Vec<Value>> { rows(&self.lock(), sql, p) }
    pub fn one(&self, sql: &str, p: P) -> Result<Option<Value>> { Ok(self.all(sql, p)?.into_iter().next()) }
    pub fn run(&self, sql: &str, p: P) -> Result<usize> { Ok(self.lock().prepare_cached(sql)?.execute(p)?) }
    pub fn int(&self, sql: &str, p: P) -> Result<i64> {
        Ok(self.lock().query_row(sql, p, |r| r.get::<_, Option<i64>>(0))?.unwrap_or(0))
    }
    /// Runs `f` in a transaction; rolls back on error.
    pub fn tx<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let mut c = self.lock();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }

    pub fn setting(&self, key: &str) -> Option<Value> {
        self.lock().query_row("SELECT value FROM settings WHERE key=?1", [key], |r| r.get::<_, String>(0)).ok()
            .and_then(|s| serde_json::from_str(&s).ok())
    }
    pub fn set_setting(&self, key: &str, v: &Value) -> Result<()> {
        self.run("INSERT INTO settings(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", &[&key, &v.to_string()])?;
        Ok(())
    }

    pub fn backup_to(&self, path: &Path) -> Result<()> {
        let mut dst = Connection::open(path)?;
        let src = self.lock();
        rusqlite::backup::Backup::new(&src, &mut dst)?.run_to_completion(500, Duration::from_millis(2), None)?;
        Ok(())
    }
    pub fn restore_from(&self, path: &Path) -> Result<()> {
        let src = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let ok: String = src.query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .map_err(|_| Error::invalid("That file is not a Clipflow backup."))?;
        let v = version(&src)?;
        if ok != "ok" || v == 0 { return Err(Error::invalid("That backup is damaged or is not a Clipflow backup.")); }
        if v > MIGRATIONS.len() { return Err(Error::invalid("That backup was made by a newer version of Clipflow. Update Clipflow first.")); }
        let mut dst = self.lock();
        rusqlite::backup::Backup::new(&src, &mut dst)?.run_to_completion(500, Duration::from_millis(2), None)?;
        setup(&dst)?;
        migrate(&dst)
    }
}

fn setup(c: &Connection) -> Result<()> {
    c.busy_timeout(Duration::from_secs(8))?;
    c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON; PRAGMA cache_size=-4000; PRAGMA temp_store=MEMORY;")?;
    Ok(())
}
fn version(c: &Connection) -> Result<usize> { Ok(c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? as usize) }
fn migrate(c: &Connection) -> Result<()> {
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(version(c)?) {
        c.execute_batch(&format!("BEGIN; {sql} PRAGMA user_version={}; COMMIT;", i + 1)).map_err(|e| {
            let _ = c.execute_batch("ROLLBACK");
            Error::from(e)
        })?;
    }
    Ok(())
}

pub fn rows(c: &Connection, sql: &str, p: P) -> Result<Vec<Value>> {
    let mut st = c.prepare_cached(sql)?;
    let names: Vec<String> = st.column_names().iter().map(|s| s.to_string()).collect();
    let mut out = Vec::new();
    let mut r = st.query(p)?;
    while let Some(row) = r.next()? {
        let mut m = Map::with_capacity(names.len());
        for (i, n) in names.iter().enumerate() {
            let v = match row.get_ref(i)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(x) => x.into(),
                ValueRef::Real(x) => x.into(),
                ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned().into(),
                ValueRef::Blob(_) => Value::Null,
            };
            match n.strip_suffix("_json") {
                Some(short) => { m.insert(short.into(), v.as_str().and_then(|s| serde_json::from_str(s).ok()).unwrap_or(Value::Null)); }
                None => { m.insert(n.clone(), v); }
            }
        }
        out.push(Value::Object(m));
    }
    Ok(out)
}
