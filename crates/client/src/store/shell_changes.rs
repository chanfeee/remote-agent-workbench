use super::LocalStore;
use crate::{ClientError, Result};
use remote_codex_core::{desktop::FileChange, session::HistoryPage};
use remote_codex_protocol::MAX_FRAME;
use sqlx::{QueryBuilder, Sqlite};
use std::collections::{HashMap, HashSet};

const MAX_ID_BYTES: usize = 1_024;
const ITEM_BATCH: usize = 200;
const MAX_OVERLAY_BYTES: usize = MAX_FRAME / 2;

struct StoredOverlay {
    turn: Option<String>,
    ambiguous: bool,
    changes: String,
}

#[derive(Clone)]
struct NativeItem {
    turn: String,
    item: String,
    eligible: bool,
}

impl LocalStore {
    /// Store the bounded service-produced diff by its originating server and native item.
    pub(crate) async fn save_shell_changes(
        &self,
        server: &str,
        thread: &str,
        item: &str,
        changes: &[FileChange],
    ) -> Result<()> {
        validate_id(server)?;
        validate_id(thread)?;
        validate_id(item)?;
        if changes.is_empty() {
            return Ok(());
        }
        if changes
            .iter()
            .any(|change| change.path.is_empty() || change.path.chars().any(char::is_control))
        {
            return Err(ClientError::Argument("invalid shell change path"));
        }
        let encoded = serde_json::to_string(changes)?;
        if encoded.len() > MAX_OVERLAY_BYTES {
            return Err(ClientError::Argument(
                "shell changes exceed the storage limit",
            ));
        }
        let mut tx = self.begin_write().await?;
        let known: Option<i64> = sqlx::query_scalar("SELECT 1 FROM connections WHERE id=?")
            .bind(server)
            .fetch_optional(&mut *tx)
            .await?;
        if known.is_none() {
            return Err(ClientError::NotFound);
        }
        let previous: Option<String> = sqlx::query_scalar(
            "SELECT changes FROM shell_change_overlays WHERE server=? AND thread=? AND item=?",
        )
        .bind(server)
        .bind(thread)
        .bind(item)
        .fetch_optional(&mut *tx)
        .await?;
        if previous.as_deref() == Some(encoded.as_str()) {
            tx.commit().await?;
            return Ok(());
        }
        if previous.as_deref().is_some_and(|value| value != encoded) {
            // The same native item key now carries different data. Its turn can no
            // longer be inferred safely from an older observation.
            sqlx::query(
                "UPDATE shell_change_overlays SET turn=NULL, ambiguous=1
                 WHERE server=? AND thread=? AND item=?",
            )
            .bind(server)
            .bind(thread)
            .bind(item)
            .execute(&mut *tx)
            .await?;
        }
        sqlx::query(
            "INSERT INTO shell_change_overlays(server,thread,item,changes) VALUES(?,?,?,?)
             ON CONFLICT(server,thread,item) DO UPDATE SET
               changes=excluded.changes",
        )
        .bind(server)
        .bind(thread)
        .bind(item)
        .bind(encoded)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Read a live overlay only after binding the item to the supplied native turn.
    /// A second turn observed for the same thread/item permanently makes it ambiguous.
    pub(crate) async fn shell_changes(
        &self,
        server: &str,
        thread: &str,
        turn: &str,
        item: &str,
    ) -> Result<Vec<FileChange>> {
        for id in [server, thread, turn, item] {
            validate_id(id)?;
        }
        let exists: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM shell_change_overlays WHERE server=? AND thread=? AND item=?",
        )
        .bind(server)
        .bind(thread)
        .bind(item)
        .fetch_optional(&self.pool)
        .await?;
        if exists.is_none() {
            return Ok(Vec::new());
        }
        let mut tx = self.begin_write().await?;
        let stored: Option<(Option<String>, i64, String)> = sqlx::query_as(
            "SELECT turn,ambiguous,changes FROM shell_change_overlays
             WHERE server=? AND thread=? AND item=?",
        )
        .bind(server)
        .bind(thread)
        .bind(item)
        .fetch_optional(&mut *tx)
        .await?;
        let changes = if let Some((bound_turn, ambiguous, changes)) = stored {
            match binding_decision(bound_turn.as_deref(), ambiguous != 0, Some(turn), false) {
                BindingDecision::Attach => Some(changes),
                BindingDecision::Bind => {
                    let updated = sqlx::query(
                        "UPDATE shell_change_overlays SET turn=?
                         WHERE server=? AND thread=? AND item=? AND turn IS NULL AND ambiguous=0",
                    )
                    .bind(turn)
                    .bind(server)
                    .bind(thread)
                    .bind(item)
                    .execute(&mut *tx)
                    .await?;
                    (updated.rows_affected() == 1).then_some(changes)
                }
                BindingDecision::Ambiguous => {
                    mark_ambiguous(&mut tx, server, thread, item).await?;
                    None
                }
            }
        } else {
            None
        };
        tx.commit().await?;
        changes
            .map(|value| serde_json::from_str(&value).map_err(ClientError::from))
            .unwrap_or_else(|| Ok(Vec::new()))
    }

    /// Attach overlays to native history items in one bounded store transaction.
    /// Native fileChange patches always win; only commandExecution items are eligible.
    pub(crate) async fn apply_shell_changes(
        &self,
        server: &str,
        page: &mut HistoryPage,
    ) -> Result<()> {
        validate_id(server)?;
        let thread = page.session.id.clone();
        validate_id(&thread)?;
        let items = native_items(page);
        let eligible_ids: HashSet<String> = items
            .iter()
            .filter(|native| native.eligible)
            .map(|native| native.item.clone())
            .collect();
        if eligible_ids.is_empty() {
            return Ok(());
        }
        let ids: Vec<String> = eligible_ids.iter().cloned().collect();
        if !has_overlays(&self.pool, server, &thread, &ids).await? {
            return Ok(());
        }
        let mut tx = self.begin_write().await?;
        let overlays = read_overlays(&mut tx, server, &thread, &ids).await?;
        if overlays.is_empty() {
            tx.commit().await?;
            return Ok(());
        }

        let mut occurrences = HashMap::<String, (String, usize)>::new();
        for native in &items {
            if eligible_ids.contains(&native.item) && overlays.contains_key(&native.item) {
                occurrences
                    .entry(native.item.clone())
                    .and_modify(|(_, count)| *count += 1)
                    .or_insert((native.turn.clone(), 1));
            }
        }
        let mut attached = HashMap::<(String, String), Vec<FileChange>>::new();
        for (item, overlay) in overlays {
            let Some((turn, occurrence_count)) = occurrences.get(&item) else {
                continue;
            };
            let decision = binding_decision(
                overlay.turn.as_deref(),
                overlay.ambiguous,
                Some(turn),
                *occurrence_count != 1,
            );
            match decision {
                BindingDecision::Attach => {
                    attached.insert(
                        (turn.clone(), item),
                        serde_json::from_str(&overlay.changes)?,
                    );
                }
                BindingDecision::Bind => {
                    let updated = sqlx::query(
                        "UPDATE shell_change_overlays SET turn=?
                         WHERE server=? AND thread=? AND item=? AND turn IS NULL AND ambiguous=0",
                    )
                    .bind(turn)
                    .bind(server)
                    .bind(&thread)
                    .bind(&item)
                    .execute(&mut *tx)
                    .await?;
                    if updated.rows_affected() == 1 {
                        attached.insert(
                            (turn.clone(), item),
                            serde_json::from_str(&overlay.changes)?,
                        );
                    }
                }
                BindingDecision::Ambiguous => {
                    mark_ambiguous(&mut tx, server, &thread, &item).await?;
                }
            }
        }
        tx.commit().await?;

        for turn in &mut page.turns {
            for item in &mut turn.items {
                if item.kind != "commandExecution" {
                    continue;
                }
                let Some(tool) = item
                    .tool
                    .as_mut()
                    .filter(|tool| tool.kind == "commandExecution" && tool.changes.is_empty())
                else {
                    continue;
                };
                if let Some(changes) = attached.remove(&(turn.id.clone(), item.id.clone())) {
                    tool.changes = changes;
                }
            }
        }
        Ok(())
    }
}

fn native_items(page: &HistoryPage) -> Vec<NativeItem> {
    page.turns
        .iter()
        .flat_map(|turn| {
            turn.items
                .iter()
                .filter(|item| {
                    item.kind == "commandExecution"
                        && item
                            .tool
                            .as_ref()
                            .is_some_and(|tool| tool.kind == "commandExecution")
                })
                .map(|item| NativeItem {
                    turn: turn.id.clone(),
                    item: item.id.clone(),
                    eligible: item
                        .tool
                        .as_ref()
                        .is_some_and(|tool| tool.changes.is_empty()),
                })
        })
        .collect()
}

#[derive(Clone, Copy)]
enum BindingDecision {
    Attach,
    Bind,
    Ambiguous,
}

fn binding_decision(
    current_turn: Option<&str>,
    already_ambiguous: bool,
    native_turn: Option<&str>,
    duplicate: bool,
) -> BindingDecision {
    if already_ambiguous || duplicate {
        BindingDecision::Ambiguous
    } else if let Some(native_turn) = native_turn {
        match current_turn {
            None => BindingDecision::Bind,
            Some(current) if current == native_turn => BindingDecision::Attach,
            Some(_) => BindingDecision::Ambiguous,
        }
    } else {
        BindingDecision::Ambiguous
    }
}

async fn mark_ambiguous(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    server: &str,
    thread: &str,
    item: &str,
) -> Result<()> {
    sqlx::query(
        "UPDATE shell_change_overlays SET turn=NULL,ambiguous=1
         WHERE server=? AND thread=? AND item=? AND ambiguous=0",
    )
    .bind(server)
    .bind(thread)
    .bind(item)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn has_overlays(
    pool: &sqlx::SqlitePool,
    server: &str,
    thread: &str,
    items: &[String],
) -> Result<bool> {
    for batch in items.chunks(ITEM_BATCH) {
        let mut query =
            QueryBuilder::<Sqlite>::new("SELECT 1 FROM shell_change_overlays WHERE server=");
        query
            .push_bind(server)
            .push(" AND thread=")
            .push_bind(thread)
            .push(" AND item IN (");
        let mut values = query.separated(",");
        for item in batch {
            values.push_bind(item);
        }
        values.push_unseparated(")");
        if query.build().fetch_optional(pool).await?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn read_overlays(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    server: &str,
    thread: &str,
    items: &[String],
) -> Result<HashMap<String, StoredOverlay>> {
    let mut result = HashMap::new();
    for batch in items.chunks(ITEM_BATCH) {
        let mut query = QueryBuilder::<Sqlite>::new(
            "SELECT item,turn,ambiguous,changes FROM shell_change_overlays WHERE server=",
        );
        query
            .push_bind(server)
            .push(" AND thread=")
            .push_bind(thread)
            .push(" AND item IN (");
        let mut values = query.separated(",");
        for item in batch {
            values.push_bind(item);
        }
        values.push_unseparated(")");
        let rows = query
            .build_query_as::<(String, Option<String>, i64, String)>()
            .fetch_all(&mut **tx)
            .await?;
        for (item, turn, ambiguous, changes) in rows {
            result.insert(
                item,
                StoredOverlay {
                    turn,
                    ambiguous: ambiguous != 0,
                    changes,
                },
            );
        }
    }
    Ok(result)
}

fn validate_id(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > MAX_ID_BYTES || value.chars().any(char::is_control) {
        return Err(ClientError::Argument("invalid shell change identity"));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
