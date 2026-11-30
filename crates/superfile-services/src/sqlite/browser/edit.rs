//! Capture a cell from the displayed snapshot, then update exactly that row in the original database.
use super::{Database, Query, balanced, quote};
use crate::{limits, work::Cancellation};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{
    Connection, OpenFlags, TransactionBehavior, params_from_iter,
    types::{Value, ValueRef},
};

#[derive(Clone)]
pub struct CellValue(Value);

impl CellValue {
    pub fn parse(input: &str) -> Result<Self> {
        let text = input.trim();
        ensure!(
            text.len() <= limits::TEXT_PAGE_BYTES as usize * 2 + 2,
            "Value exceeds the editing limit"
        );
        let value = if text.eq_ignore_ascii_case("null") {
            Value::Null
        } else if let Some(hex) = text
            .strip_prefix("X'")
            .or_else(|| text.strip_prefix("x'"))
            .and_then(|s| s.strip_suffix('\''))
        {
            ensure!(
                hex.len() % 2 == 0 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
                "Invalid hexadecimal blob"
            );
            Value::Blob(
                hex.as_bytes()
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|chunk| {
                        u8::from_str_radix(std::str::from_utf8(chunk).unwrap(), 16).unwrap()
                    })
                    .collect(),
            )
        } else {
            match serde_json::from_str::<serde_json::Value>(text)? {
                serde_json::Value::String(s) => Value::Text(s),
                serde_json::Value::Number(n) if n.is_i64() => Value::Integer(n.as_i64().unwrap()),
                serde_json::Value::Number(n) if n.is_f64() => Value::Real(n.as_f64().unwrap()),
                _ => bail!("Use a quoted string, signed integer, real number, NULL, or X'hex'"),
            }
        };
        Ok(Self(value))
    }
}

pub struct CellEdit {
    original_identity: (u64, u64),
    table: String,
    schema: i64,
    column: usize,
    names: Vec<String>,
    keys: Vec<(String, Value)>,
    row: Vec<Value>,
}

impl CellEdit {
    pub fn literal(&self) -> String {
        match &self.row[self.column] {
            Value::Null => "null".into(),
            Value::Integer(n) => n.to_string(),
            Value::Real(f) => format!("{f:?}"),
            Value::Text(s) => serde_json::Value::String(s.clone()).to_string(),
            Value::Blob(b) => format!(
                "X'{}'",
                b.iter().map(|n| format!("{n:02x}")).collect::<String>()
            ),
        }
    }
}

fn values(row: &rusqlite::Row<'_>, start: usize, count: usize) -> Result<Vec<Value>> {
    (start..start + count)
        .map(|i| {
            Ok(match row.get_ref(i)? {
                ValueRef::Text(bytes) => Value::Text(std::str::from_utf8(bytes)?.to_owned()),
                ValueRef::Integer(value) => Value::Integer(value),
                ValueRef::Real(value) => Value::Real(value),
                ValueRef::Null => Value::Null,
                ValueRef::Blob(value) => Value::Blob(value.to_owned()),
            })
        })
        .collect()
}

impl Database {
    pub fn can_edit_source(&self) -> bool {
        self.original.is_some()
    }

    pub fn editable_cell(
        &self,
        query: &Query,
        row: usize,
        column: usize,
        cancel: &Cancellation,
    ) -> Result<Option<CellEdit>> {
        if self.original.is_none() || column >= query.columns.len() {
            return Ok(None);
        }
        let connection = self.connection(cancel, query.seconds)?;
        let (kind, without_rowid): (String, bool) = connection.query_row(
            "SELECT type,wr FROM pragma_table_list WHERE schema='main' AND name=?",
            [&query.table],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if kind != "table" || query.table.to_ascii_lowercase().starts_with("sqlite_") {
            return Ok(None);
        }
        let columns = connection
            .prepare("SELECT name,pk,hidden FROM pragma_table_xinfo(?) ORDER BY cid")?
            .query_map([&query.table], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, usize>(1)?,
                    r.get::<_, usize>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let names = query.columns.clone();
        if !columns.iter().map(|c| &c.0).eq(&names) || columns[column].2 != 0 {
            return Ok(None);
        }
        let rowid = ["rowid", "_rowid_", "oid"]
            .into_iter()
            .find(|alias| !names.iter().any(|name| name.eq_ignore_ascii_case(alias)));
        let keys = if !without_rowid && let Some(alias) = rowid {
            vec![alias.to_owned()]
        } else {
            let mut pk = columns.iter().filter(|c| c.1 != 0).collect::<Vec<_>>();
            pk.sort_by_key(|c| c.1);
            pk.into_iter().map(|c| c.0.clone()).collect()
        };
        if keys.is_empty() {
            return Ok(None);
        }
        let (tail, args) = Self::tail(query);
        let offset = query
            .page
            .saturating_mul(limits::SQLITE_PAGE_ROWS)
            .saturating_add(row);
        let from = format!("FROM {}{tail} LIMIT 1 OFFSET {offset}", quote(&query.table));
        let sizes = names
            .iter()
            .map(|n| format!("coalesce(octet_length({}),0)", quote(n)))
            .collect::<Vec<_>>();
        let size_sql = balanced("+", &sizes);
        let size: u64 = connection.query_row(
            &format!("SELECT {size_sql} {from}"),
            params_from_iter(&args),
            |r| r.get(0),
        )?;
        if size > limits::TEXT_PAGE_BYTES {
            return Ok(None);
        }
        let read_values = |cols: &[String]| -> Result<Vec<Value>> {
            let projection = cols
                .iter()
                .map(|name| quote(name))
                .collect::<Vec<_>>()
                .join(",");
            let mut stmt = connection.prepare(&format!("SELECT {projection} {from}"))?;
            let mut rows = stmt.query(params_from_iter(&args))?;
            values(
                rows.next()?.context("Cell no longer exists")?,
                0,
                cols.len(),
            )
        };
        let snapshot = read_values(&names)?;
        let key_values = read_values(&keys)?;
        if key_values.contains(&Value::Null) {
            return Ok(None);
        }
        let schema = connection.pragma_query_value(None, "schema_version", |row| row.get(0))?;
        Ok(Some(CellEdit {
            original_identity: self.original.as_ref().unwrap().1,
            table: query.table.clone(),
            schema,
            column,
            names,
            keys: keys.into_iter().zip(key_values).collect(),
            row: snapshot,
        }))
    }

    pub fn write_cell(
        &self,
        edit: &CellEdit,
        next: CellValue,
        cancel: &Cancellation,
    ) -> Result<()> {
        let (path, id) = self
            .original
            .as_ref()
            .context("This preview is read-only")?;
        ensure!(
            *id == edit.original_identity,
            "Cell belongs to another database"
        );
        let verify_file = || -> Result<()> {
            ensure!(
                crate::platform::path_identity(path)? == *id,
                "Database was replaced on disk"
            );
            Ok(())
        };
        let _access = crate::sqlite::source_access(*id);
        cancel.check()?;
        verify_file()?;
        let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.busy_timeout(std::time::Duration::from_millis(
            limits::SQLITE_BUSY_MILLISECONDS as u64,
        ))?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON;")?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        verify_file()?;
        cancel.check()?;
        let version: i64 = tx.pragma_query_value(None, "schema_version", |r| r.get(0))?;
        ensure!(
            version == edit.schema,
            "Database schema changed. Reopen the cell."
        );
        let mut args = Vec::new();
        // Match every original column with binary collation and its exact SQLite storage type.
        // Never address a live row by its position in a sorted or filtered preview.
        let predicate = edit
            .keys
            .iter()
            .map(|(k, v)| (k, v))
            .chain(edit.names.iter().zip(&edit.row))
            .map(|(name, value)| {
                args.push(value.clone());
                let n = args.len();
                let name = quote(name);
                format!("({name} COLLATE BINARY IS ?{n} AND typeof({name})=typeof(?{n}))")
            })
            .collect::<Vec<_>>();
        let predicate = balanced("AND", &predicate);
        args.push(next.0);
        let sql = format!(
            "UPDATE {} SET {}=?{} WHERE {predicate}",
            quote(&edit.table),
            quote(&edit.names[edit.column]),
            args.len()
        );
        ensure!(
            tx.execute(&sql, params_from_iter(args))? == 1,
            "Row changed. Refresh the table before editing."
        );
        cancel.check()?;
        verify_file()?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sqlite::browser::{open, open_local};

    #[test]
    fn edit_a_wide_table_without_exceeding_sql_expression_depth() -> Result<()> {
        let d = tempfile::tempdir()?;
        let path = d.path().join("wide.sqlite");
        let db = Connection::open(&path)?;
        let columns = (0..1100)
            .map(|i| format!("c{i} INTEGER"))
            .collect::<Vec<_>>()
            .join(",");
        db.execute_batch(&format!(
            "CREATE TABLE wide ({columns}); INSERT INTO wide(c0,c1099) VALUES(3,4);"
        ))?;
        let cancel = Cancellation::default();
        let preview = open_local(&path, &cancel)?;
        let schema = preview.columns("wide", &cancel)?;
        let query = Query {
            table: "wide".into(),
            columns: schema.names,
            order: schema.order,
            ..Default::default()
        };
        let field = preview.editable_cell(&query, 0, 1099, &cancel)?.unwrap();
        preview.write_cell(&field, CellValue::parse("5")?, &cancel)?;
        assert_eq!(
            db.query_row("SELECT c1099 FROM wide", [], |r| r.get::<_, i64>(0))?,
            5
        );
        Ok(())
    }

    #[test]
    fn editing_uses_original_rows_typed_values_and_stable_keys() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("notes.db");
        let connection = Connection::open(&path)?;
        connection.execute_batch(
            r#"
            CREATE TABLE "my"" notes" (id INTEGER PRIMARY KEY, value TEXT, revision INTEGER);
            INSERT INTO "my"" notes" VALUES (1,'b',0),(2,'a',0);
            CREATE TABLE composite(a TEXT,b TEXT,v, PRIMARY KEY(a,b)) WITHOUT ROWID;
            INSERT INTO composite VALUES ('a','b',NULL);
            CREATE TABLE shadow(rowid, _rowid_, oid, val);
            INSERT INTO shadow VALUES (1,1,1,1);
            CREATE VIEW displayed AS SELECT * FROM composite;
            CREATE TABLE computed(n INTEGER, doubled AS (n*2), "WITHOUT ROWID" TEXT);
            INSERT INTO computed(n) VALUES(4);
        "#,
        )?;
        let cancel = Cancellation::default();
        let db = open_local(&path, &cancel)?;
        let query = |name: &str| -> Result<Query> {
            let columns = db.columns(name, &cancel)?;
            Ok(Query {
                table: name.into(),
                columns: columns.names,
                order: columns.order,
                ..Default::default()
            })
        };
        let mut notes = query("my\" notes")?;
        notes.sort = Some((1, false));
        let first = db.editable_cell(&notes, 0, 1, &cancel)?.unwrap();
        assert_eq!(first.literal(), "\"a\"");
        db.write_cell(&first, CellValue::parse("null")?, &cancel)?;
        assert_eq!(
            connection.query_row(r#"SELECT value FROM "my"" notes" WHERE id=2"#, [], |r| {
                r.get::<_, Option<String>>(0)
            })?,
            None
        );

        let second = db.editable_cell(&notes, 1, 1, &cancel)?.unwrap();
        connection.execute_batch(r#"UPDATE "my"" notes" SET revision=1 WHERE id=1"#)?;
        assert!(
            db.write_cell(&second, CellValue::parse("\"overwrite\"")?, &cancel)
                .is_err()
        );
        assert_eq!(
            connection.query_row(r#"SELECT value FROM "my"" notes" WHERE id=1"#, [], |r| {
                r.get::<_, String>(0)
            })?,
            "b"
        );
        let composite = query("composite")?;
        let edit = db.editable_cell(&composite, 0, 2, &cancel)?.unwrap();
        db.write_cell(&edit, CellValue::parse("X'00ff'")?, &cancel)?;
        assert_eq!(
            connection.query_row("SELECT v FROM composite", [], |r| r.get::<_, Vec<u8>>(0))?,
            vec![0, 255]
        );
        for name in ["displayed", "shadow"] {
            assert!(db.editable_cell(&query(name)?, 0, 0, &cancel)?.is_none());
        }
        let computed = query("computed")?;
        assert_eq!(computed.order, vec!["_rowid_".to_owned()]);
        assert!(db.editable_cell(&computed, 0, 1, &cancel)?.is_none());
        let editable = db.editable_cell(&computed, 0, 0, &cancel)?.unwrap();
        db.write_cell(&editable, CellValue::parse("8")?, &cancel)?;
        assert_eq!(
            connection.query_row("SELECT doubled FROM computed", [], |r| r.get::<_, i64>(0))?,
            16
        );
        let derived = open(&path, &cancel)?;
        assert!(derived.editable_cell(&notes, 0, 0, &cancel)?.is_none());
        assert!(
            derived
                .write_cell(&second, CellValue::parse("1")?, &cancel)
                .is_err()
        );
        Ok(())
    }
}
