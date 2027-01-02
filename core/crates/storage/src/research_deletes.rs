//! Deleting a chat's research together with the chat.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::Connection;

use crate::chat_writes::chat_exists;
use crate::columns::text_in;
use crate::research::{ensure_schema, prune_snapshots, table_exists};
use crate::{Storage, StorageError};

/// The chats deleted since the database was opened, to tell them from chats that are only not saved yet.
pub(crate) struct GoneChats {
    opened_ms: i64,
    ids: Mutex<HashSet<String>>,
}

impl GoneChats {
    pub(crate) fn since_now() -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis());
        Self {
            opened_ms: i64::try_from(now).unwrap_or(0),
            ids: Mutex::default(),
        }
    }

    fn ids(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.ids.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn add(&self, chat_id: &str) {
        self.ids().insert(chat_id.to_owned());
    }

    /// Whether the chat was deleted and has not been saved again, as after a delete that failed part-way.
    pub(crate) fn holds(
        &self,
        conn: &Connection,
        chat_id: Option<&str>,
    ) -> Result<bool, StorageError> {
        match chat_id {
            Some(id) if self.ids().contains(id) => Ok(!chat_exists(conn, id)?),
            _ => Ok(false),
        }
    }
}

/// What decides whether a run is looked at.
struct Owned {
    chat_id: String,
    workspace_id: Option<String>,
    started_at: i64,
    on_disk: bool,
}

struct Run {
    id: String,
    chat_id: String,
    /// The chats whose messages show it: its own, and forks of that.
    shown_by: Vec<String>,
    /// Its rows in the search table, which can only be found by reading all of it.
    search_rows: Vec<i64>,
}

/// Leftover runs removed at a time, so other work on the database waits only briefly.
pub(crate) const BATCH: usize = 5;
pub(crate) const PAUSE: Duration = Duration::from_millis(20);

/// The runs a delete may take. Messages and search rows are read once, however many chats and runs go.
pub(crate) struct Doomed {
    runs: Vec<Run>,
}

impl Doomed {
    /// Finds the runs of these chats, and of the project's chats that are not on disk.
    pub(crate) fn find(
        conn: &Connection,
        gone: &GoneChats,
        chats: &[&str],
        workspace: Option<&str>,
    ) -> Result<Self, StorageError> {
        for id in chats {
            gone.add(id);
        }
        Self::matching(conn, |run| {
            chats.contains(&run.chat_id.as_str())
                || (!run.on_disk && workspace.is_some() && run.workspace_id.as_deref() == workspace)
        })
    }

    fn matching(conn: &Connection, wanted: impl Fn(&Owned) -> bool) -> Result<Self, StorageError> {
        let mut doomed = Self { runs: Vec::new() };
        if !table_exists(conn, "research_runs")? {
            return Ok(doomed);
        }
        ensure_schema(conn)?;
        let mut statement = conn.prepare(
            "SELECT id, chat_id, workspace_id, started_at,
               EXISTS (SELECT 1 FROM chats WHERE chats.id = chat_id)
             FROM research_runs WHERE chat_id IS NOT NULL",
        )?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let owned = Owned {
                chat_id: row.get(1)?,
                workspace_id: row.get(2)?,
                started_at: row.get(3)?,
                on_disk: row.get(4)?,
            };
            if wanted(&owned) {
                doomed.runs.push(Run {
                    id: row.get(0)?,
                    chat_id: owned.chat_id,
                    shown_by: Vec::new(),
                    search_rows: Vec::new(),
                });
            }
        }
        if !doomed.runs.is_empty() {
            doomed.look_up(conn)?;
        }
        Ok(doomed)
    }

    fn look_up(&mut self, conn: &Connection) -> Result<(), StorageError> {
        let places: HashMap<String, usize> = self
            .runs
            .iter()
            .enumerate()
            .map(|(place, run)| (run.id.clone(), place))
            .collect();
        let mut messages = conn.prepare(
            "SELECT chat_id, payload FROM messages WHERE instr(payload, '\"researchRun\"')",
        )?;
        let mut rows = messages.query([])?;
        while let Some(row) = rows.next()? {
            let (Some(chat_id), Some(payload)) = (text_in(row, 0)?, text_in(row, 1)?) else {
                continue;
            };
            // A run id has nothing JSON escapes, so it stands alone between two quotes.
            for text in payload.split('"') {
                if let Some(place) = places.get(text) {
                    self.runs[*place].shown_by.push(chat_id.clone());
                }
            }
        }
        let mut search = conn.prepare("SELECT rowid, run_id FROM research_search")?;
        let mut rows = search.query([])?;
        while let Some(row) = rows.next()? {
            if let Some(place) = text_in(row, 1)?.and_then(|run_id| places.get(&run_id)) {
                self.runs[*place].search_rows.push(row.get(0)?);
            }
        }
        Ok(())
    }

    /// Removes the runs whose chat is gone by now. One a remaining chat still shows, such as a fork, becomes that
    /// chat's own and goes with it later.
    pub(crate) fn drop_orphans(
        &self,
        conn: &Connection,
        gone: &GoneChats,
    ) -> Result<(), StorageError> {
        for run in &self.runs {
            run.pass_on(conn)?;
        }
        drop_runs(conn, gone, &self.runs)
    }
}

impl Run {
    /// Gives the run to a remaining chat that shows it, if its own is gone.
    fn pass_on(&self, conn: &Connection) -> Result<(), StorageError> {
        if chat_exists(conn, &self.chat_id)? {
            return Ok(());
        }
        for chat_id in &self.shown_by {
            if chat_exists(conn, chat_id)? {
                conn.prepare_cached("UPDATE research_runs SET chat_id = ?2 WHERE id = ?1")?
                    .execute([&self.id, chat_id])?;
                break;
            }
        }
        Ok(())
    }
}

/// Removes those of the runs that belong to no chat on disk.
fn drop_runs(conn: &Connection, gone: &GoneChats, runs: &[Run]) -> Result<(), StorageError> {
    let mut dropped = false;
    for run in runs {
        // Its sources, notes and events cascade.
        let removed = conn
            .prepare_cached(
                "DELETE FROM research_runs WHERE id = ?1
                   AND NOT EXISTS (SELECT 1 FROM chats WHERE chats.id = chat_id)",
            )?
            .execute([&run.id])?;
        if removed == 0 {
            continue;
        }
        dropped = true;
        gone.add(&run.chat_id);
        for row in &run.search_rows {
            conn.prepare_cached("DELETE FROM research_search WHERE rowid = ?1")?
                .execute([row])?;
        }
    }
    if dropped {
        prune_snapshots(conn)?;
    }
    Ok(())
}

impl Storage {
    /// Removes the research of chats deleted before the database was opened, by a build that left it behind.
    /// Newer runs without a chat on disk stay, since that chat may only not be saved yet.
    pub fn drop_research_leftovers(&self) -> Result<(), StorageError> {
        let gone = &self.gone_chats;
        let leftovers = self.write("findResearchLeftovers", |conn| {
            let tx = conn.transaction()?;
            let found =
                Doomed::matching(&tx, |run| !run.on_disk && run.started_at < gone.opened_ms)?;
            for run in &found.runs {
                run.pass_on(&tx)?;
            }
            tx.commit()?;
            Ok(found)
        })?;
        for batch in leftovers.runs.chunks(BATCH) {
            // The lock goes to whoever asks first, so without a pause this loop would keep it to itself.
            std::thread::sleep(PAUSE);
            self.write("dropResearchLeftovers", |conn| {
                let tx = conn.transaction()?;
                drop_runs(&tx, gone, batch)?;
                tx.commit()?;
                Ok(())
            })?;
        }
        Ok(())
    }
}

/// Removes all research, for a delete of every chat.
pub(crate) fn clear(conn: &Connection, gone: &GoneChats) -> Result<(), StorageError> {
    let mut chats = conn.prepare("SELECT id FROM chats WHERE id IS NOT NULL")?;
    let ids = chats.query_map([], |row| row.get::<_, String>(0))?;
    for id in ids {
        gone.add(&id?);
    }
    if !table_exists(conn, "research_runs")? {
        return Ok(());
    }
    ensure_schema(conn)?;
    let mut owners = conn.prepare("SELECT chat_id FROM research_runs WHERE chat_id IS NOT NULL")?;
    let ids = owners.query_map([], |row| row.get::<_, String>(0))?;
    for id in ids {
        gone.add(&id?);
    }
    // Emptying a full-text table goes word by word, so it is made anew instead.
    conn.execute_batch(
        "DROP TABLE research_search; DELETE FROM research_runs; DELETE FROM research_snapshots;",
    )?;
    ensure_schema(conn)?;
    Ok(())
}
