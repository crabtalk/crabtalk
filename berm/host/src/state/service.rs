//! The `services` table and what a service's calls commit beside it.

use crate::{images::Stored, state::store::Store};
use anyhow::Result;
use axum::http::HeaderValue;
use berm::{Client, Write};
use berm_api::{digest, host::Caller, remix::Text, schedule as cron};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
};

/// One service, as a row.
pub(crate) struct Row {
    pub scope: String,
    pub name: String,
    pub reference: String,
    pub digest: String,
    /// Bytes its database may hold.
    pub size: u64,
    /// The project it was last deployed in.
    pub project: Option<String>,
    pub code_bytes: Option<u64>,
    pub storage_id: String,
    /// A remix's text in place of its image's.
    pub text: Option<Text>,
    /// A remix's cron expressions in place of its image's.
    pub schedules: BTreeMap<String, String>,
    /// A remix's var values in place of its image's.
    pub vars: BTreeMap<String, String>,
}

/// The columns [`Row::read`] reads, in its order.
const COLUMNS: &str =
    "scope, name, reference, digest, size, project, code_bytes, storage_id, text, schedules, vars";

impl Row {
    /// The registry reference it runs, none for an uploaded image.
    pub(crate) fn registry(&self) -> Option<String> {
        (!Stored::uploaded(&self.reference, &self.digest)).then(|| self.reference.clone())
    }

    /// One row selected as [`COLUMNS`] lists them.
    fn read(row: &rusqlite::Row) -> rusqlite::Result<Self> {
        fn json<T: serde::de::DeserializeOwned>(index: usize, text: String) -> rusqlite::Result<T> {
            serde_json::from_str(&text).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    index,
                    rusqlite::types::Type::Text,
                    error.into(),
                )
            })
        }
        Ok(Row {
            scope: row.get(0)?,
            name: row.get(1)?,
            reference: row.get(2)?,
            digest: row.get(3)?,
            size: row.get::<_, i64>(4)? as u64,
            project: row.get(5)?,
            code_bytes: row.get::<_, Option<i64>>(6)?.map(|bytes| bytes as u64),
            storage_id: row.get(7)?,
            text: row
                .get::<_, Option<String>>(8)?
                .map(|text| json(8, text))
                .transpose()?,
            schedules: json(9, row.get(9)?)?,
            vars: json(10, row.get(10)?)?,
        })
    }
}

/// Every deployed service.
pub(crate) async fn all(store: &Store) -> Result<Vec<Row>> {
    store
        .read(|conn| {
            let mut statement = conn.prepare(&format!("SELECT {COLUMNS} FROM services"))?;
            let rows = statement.query_map([], Row::read)?;
            rows.collect()
        })
        .await
}

/// What `scope/name` runs, if it exists.
pub(crate) async fn row(store: &Store, scope: &str, name: &str) -> Result<Option<Row>> {
    let (scope, name) = (scope.to_owned(), name.to_owned());
    store
        .read(move |conn| {
            conn.prepare_cached(&format!(
                "SELECT {COLUMNS} FROM services WHERE scope = ?1 AND name = ?2"
            ))?
            .query_row(params![scope, name], Row::read)
            .optional()
        })
        .await
}

/// Every service in `scope`, by name.
pub(crate) async fn scoped(store: &Store, scope: &str) -> Result<HashMap<String, Row>> {
    let scope = scope.to_owned();
    store
        .read(move |conn| {
            conn.prepare_cached(&format!("SELECT {COLUMNS} FROM services WHERE scope = ?1"))?
                .query_map(params![scope], |row| Ok((row.get(1)?, Row::read(row)?)))?
                .collect()
        })
        .await
}

/// What a service's queries read, as of one commit.
pub(crate) struct Revision {
    pub commits: i64,
    storage_id: String,
    vars: String,
}

impl Revision {
    /// `scope/name`'s, if it exists.
    pub(crate) async fn read(store: &Store, scope: &str, name: &str) -> Result<Option<Self>> {
        let (scope, name) = (scope.to_owned(), name.to_owned());
        store
            .read(move |conn| {
                conn.prepare_cached(
                    "SELECT commits, storage_id, vars FROM services WHERE scope = ?1 AND name = ?2",
                )?
                .query_row(params![scope, name], |row| {
                    Ok(Self {
                        commits: row.get(0)?,
                        storage_id: row.get(1)?,
                        vars: row.get(2)?,
                    })
                })
                .optional()
            })
            .await
    }

    /// The `ETag` of what the image `image` answers `caller` at this revision:
    /// a guest reads who called it and from where.
    pub(crate) fn tag(
        &self,
        image: &str,
        caller: Option<&Caller>,
        client: &Client,
    ) -> Result<HeaderValue> {
        let read = serde_json::to_vec(&(
            self.commits,
            &self.storage_id,
            &self.vars,
            image,
            caller,
            client.key.as_deref(),
            client.ip,
        ))?;
        Ok(HeaderValue::from_str(&format!(
            "\"{}\"",
            digest::hex(&read)
        ))?)
    }
}

/// Advance `scope/name`'s commit count for data replaced outside a commit.
pub(crate) async fn advance(store: &Store, scope: &str, name: &str) -> Result<()> {
    let (scope, name) = (scope.to_owned(), name.to_owned());
    store.run(move |conn| count(conn, &scope, &name)).await
}

fn count(conn: &Connection, scope: &str, name: &str) -> rusqlite::Result<()> {
    conn.prepare_cached(
        "UPDATE services SET commits = commits + 1 WHERE scope = ?1 AND name = ?2",
    )?
    .execute(params![scope, name])?;
    Ok(())
}

/// Point `scope/name` at a new version, creating the service on its first
/// deploy, in `project` when one is given and otherwise the project it was
/// in, and record the tools `deprecated` in it: each keeps the time it was
/// first deployed deprecated, `now` in epoch seconds for one deprecated by this
/// deploy, and the rest are forgotten with their sunsets.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn install(
    store: &Store,
    scope: &str,
    name: &str,
    reference: &str,
    digest: &str,
    version: &str,
    size: u64,
    code_bytes: u64,
    storage_id: &str,
    deprecated: Vec<String>,
    cron_tools: Vec<String>,
    crons: BTreeMap<String, String>,
    stopped: bool,
    project: Option<String>,
    vars: &BTreeMap<String, String>,
    text: Option<&Text>,
    schedules: &BTreeMap<String, String>,
    now: i64,
    seed: Option<PathBuf>,
) -> Result<()> {
    let row = [scope, name, reference, digest, version, storage_id].map(str::to_owned);
    let text = text.map(serde_json::to_string).transpose()?;
    let schedules = serde_json::to_string(schedules)?;
    let vars = serde_json::to_string(vars)?;
    let declared = declare(&cron_tools, &crons, now)?;
    store
        .run(move |conn| {
            let [scope, name, reference, digest, version, storage_id] = row;
            if let Some(seed) = &seed {
                conn.execute("ATTACH DATABASE ?1 AS export_seed", [seed.to_string_lossy().as_ref()])?;
            }
            let result = (|| {
                let tx = conn.transaction()?;
                tx.execute(
                    "INSERT INTO services
                         (scope, name, reference, digest, version, size, stopped, project, code_bytes, storage_id, text, schedules, vars)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
                     ON CONFLICT (scope, name) DO UPDATE
                        SET reference = excluded.reference, digest = excluded.digest,
                            version = excluded.version, size = excluded.size,
                            stopped = excluded.stopped, code_bytes = excluded.code_bytes,
                            storage_id = excluded.storage_id,
                            text = excluded.text, schedules = excluded.schedules,
                            vars = excluded.vars,
                            project = COALESCE(excluded.project, services.project),
                            updated_at = unixepoch()",
                    params![
                        scope,
                        name,
                        reference,
                        digest,
                        version,
                        size as i64,
                        stopped,
                        project,
                        code_bytes as i64,
                        storage_id,
                        text,
                        schedules,
                        vars
                    ],
                )?;
                deprecate(&tx, &scope, &name, &deprecated, now)?;
                schedule(&tx, &scope, &name, &cron_tools, &declared)?;
                if seed.is_some() {
                    tx.execute("INSERT INTO service_state(scope,name,key,value) SELECT ?1,?2,key,value FROM export_seed._berm_state", params![scope, name])?;
                }
                tx.commit()
            })();
            if seed.is_some() {
                let detached = conn.execute_batch("DETACH DATABASE export_seed");
                result?;
                detached
            } else {
                result
            }
        })
        .await
}

/// Each of `cron_tools` with the expression `crons` sets for it and its next
/// firing after `now`, in epoch milliseconds.
fn declare(
    cron_tools: &[String],
    crons: &BTreeMap<String, String>,
    now: i64,
) -> Result<Vec<Declared>> {
    cron_tools
        .iter()
        .map(|tool| {
            let cron = crons.get(tool).cloned();
            let due = cron
                .as_deref()
                .map(|cron| cron::next(cron, now))
                .transpose()?;
            Ok(Declared {
                tool: tool.clone(),
                cron,
                due,
            })
        })
        .collect()
}

/// A cron tool as a deploy sets it.
struct Declared {
    tool: String,
    cron: Option<String>,
    /// Its next firing, in epoch milliseconds.
    due: Option<i64>,
}

/// Keep `scope/name`'s deprecations to `deprecated`, each new one since `now`,
/// in epoch milliseconds.
fn deprecate(
    tx: &Transaction,
    scope: &str,
    name: &str,
    deprecated: &[String],
    now: i64,
) -> rusqlite::Result<()> {
    let kept = serde_json::to_string(deprecated).unwrap_or_default();
    tx.execute(
        "DELETE FROM service_deprecations
          WHERE scope = ?1 AND name = ?2
            AND tool NOT IN (SELECT value FROM json_each(?3))",
        params![scope, name, kept],
    )?;
    for tool in deprecated {
        tx.execute(
            "INSERT INTO service_deprecations (scope, name, tool, since)
             VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING",
            params![scope, name, tool, now / 1000],
        )?;
    }
    Ok(())
}

/// Install the manifest schedules, preserving the due time of unchanged
/// expressions, and an expression its owners set in place of the last
/// manifest's.
fn schedule(
    tx: &Transaction,
    scope: &str,
    name: &str,
    cron_tools: &[String],
    declared: &[Declared],
) -> rusqlite::Result<()> {
    tx.execute(
        "DELETE FROM service_wakes
          WHERE scope = ?1 AND name = ?2 AND slot <> ''
            AND slot NOT IN (SELECT value FROM json_each(?3))",
        params![
            scope,
            name,
            serde_json::to_string(cron_tools).unwrap_or_default()
        ],
    )?;
    for Declared { tool, cron, due } in declared {
        tx.execute(
            "INSERT INTO service_wakes
                    (scope, name, slot, service, tool, args, due, cron, declared)
             VALUES (?1, ?2, ?3, ?2, ?3, '', ?5, ?4, ?4)
             ON CONFLICT (scope, name, slot) DO UPDATE
                SET due = IIF(service_wakes.cron IS NOT service_wakes.declared
                                  OR service_wakes.cron IS excluded.cron,
                              service_wakes.due, excluded.due),
                    cron = IIF(service_wakes.cron IS NOT service_wakes.declared,
                               service_wakes.cron, excluded.cron),
                    declared = excluded.declared",
            params![scope, name, tool, cron, due],
        )?;
    }

    Ok(())
}

/// Delete `scope/name` and every row beside it. `false` when there was none.
pub(crate) async fn remove(store: &Store, scope: &str, name: &str) -> Result<bool> {
    let (scope, name) = (scope.to_owned(), name.to_owned());
    store
        .run(move |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "DELETE FROM service_nested_calls WHERE scope = ?1 AND name = ?2",
                params![scope, name],
            )?;
            let removed = tx.execute(
                "DELETE FROM services WHERE scope = ?1 AND name = ?2",
                params![scope, name],
            )?;
            tx.commit()?;
            Ok(removed == 1)
        })
        .await
}

/// What `scope/name` last committed under `key`.
pub(crate) async fn read(
    store: &Store,
    scope: &str,
    name: &str,
    key: String,
) -> Result<Option<Vec<u8>>> {
    let (scope, name) = (scope.to_owned(), name.to_owned());
    store
        .read(move |conn| {
            conn.query_row(
                "SELECT value FROM service_state WHERE scope = ?1 AND name = ?2 AND key = ?3",
                params![scope, name, key],
                |row| row.get(0),
            )
            .optional()
        })
        .await
}

/// Commit one service's `writes` inside `tx`: upsert them, remove the keys
/// written `None`, and advance its commit count.
pub(crate) fn commit(
    tx: &Transaction<'_>,
    scope: &str,
    name: &str,
    writes: &[Write],
) -> rusqlite::Result<()> {
    count(tx, scope, name)?;
    let mut upsert = tx.prepare_cached(
        "INSERT INTO service_state (scope, name, key, value) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (scope, name, key) DO UPDATE SET value = excluded.value",
    )?;
    let mut remove =
        tx.prepare_cached("DELETE FROM service_state WHERE scope = ?1 AND name = ?2 AND key = ?3")?;
    for Write { key, value, .. } in writes {
        match value {
            Some(value) => upsert.execute(params![scope, name, key, value])?,
            None => remove.execute(params![scope, name, key])?,
        };
    }
    Ok(())
}

/// Record the footprint of a deployment restored from an older schema.
pub(crate) async fn footprint(store: &Store, scope: &str, name: &str, bytes: u64) -> Result<()> {
    let (scope, name) = (scope.to_owned(), name.to_owned());
    store
        .run(move |conn| {
            conn.execute(
                "UPDATE services SET code_bytes = ?3 WHERE scope = ?1 AND name = ?2",
                params![scope, name, bytes as i64],
            )?;
            Ok(())
        })
        .await
}

/// A KV-only seed holds only the key-value table.
pub(crate) fn check_seed(path: &Path) -> Result<()> {
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let tables: Vec<(String, String)> = conn.prepare("SELECT name,type FROM sqlite_schema WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%'")?.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    anyhow::ensure!(
        tables == [("_berm_state".into(), "table".into())],
        "A service without SQL accepts a seed containing only its key-value state"
    );
    let valid: bool = conn.query_row("SELECT COUNT(*) = COUNT(DISTINCT key) AND COUNT(*) = COUNT(CASE WHEN typeof(key) = 'text' AND typeof(value) = 'blob' THEN 1 END) FROM _berm_state", [], |row| row.get(0))?;
    anyhow::ensure!(
        valid,
        "A key-value seed requires unique text keys and byte values"
    );
    Ok(())
}
