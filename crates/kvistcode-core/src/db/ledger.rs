//! The usage ledger: what agents spent, per day, kept after the agents are gone.
//!
//! * One row per day, agent, account and model, added to as spend comes in (the deltas
//!   `manager/budgets.rs` already counts toward the daily limits). Rows are never removed:
//!   deleting an agent only marks its rows `gone`, so a project's spend and the Usage
//!   history still count it.
//! * Created with `CREATE TABLE IF NOT EXISTS`: an older Kvistcode opening the database
//!   ignores the table, and a database from before it starts with an empty ledger (the
//!   agents' own totals still hold everything from before).

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use super::Db;

pub(super) const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS spend_daily (
    day             TEXT NOT NULL,
    agent_id        TEXT NOT NULL,
    account_id      TEXT NOT NULL,
    model           TEXT NOT NULL,
    provider        TEXT NOT NULL,
    custom_agent_id TEXT NOT NULL DEFAULT '',
    project_path    TEXT NOT NULL,
    usd             REAL NOT NULL DEFAULT 0,
    tokens          REAL NOT NULL DEFAULT 0,
    turns           INTEGER NOT NULL DEFAULT 0,
    gone            INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (day, agent_id, account_id, model)
);
CREATE INDEX IF NOT EXISTS spend_daily_project ON spend_daily(project_path);
"#;

/// Who spent: one agent on one day, on one account and model.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LedgerKey {
    /// Local date, `YYYY-MM-DD`.
    pub day: String,
    pub agent_id: String,
    pub account_id: String,
    /// The model's name as the agent showed it; empty when unknown.
    pub model: String,
    pub provider: String,
    pub custom_agent_id: String,
    pub project_path: String,
}

/// What was added for a key.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LedgerDelta {
    pub usd: f64,
    pub tokens: f64,
    pub turns: i64,
}

impl LedgerDelta {
    pub fn add(&mut self, other: LedgerDelta) {
        self.usd += other.usd;
        self.tokens += other.tokens;
        self.turns += other.turns;
    }
}

/// One day of spend for the Usage view (agents are folded together; `deleted` rows are
/// from agents that no longer exist, so they're counted on top of the agents' totals).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageRow {
    pub day: String,
    pub provider: String,
    pub account_id: String,
    #[serde(default)]
    pub custom_agent_id: Option<String>,
    pub project_path: String,
    #[serde(default)]
    pub model: Option<String>,
    pub usd: f64,
    pub tokens: i64,
    pub turns: i64,
    #[serde(default)]
    pub deleted: bool,
}

/// What a project's deleted agents spent, all time.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GoneSpend {
    pub usd: f64,
    pub tokens: f64,
    pub turns: f64,
}

pub(super) fn ensure(conn: &Connection) -> anyhow::Result<()> {
    conn.execute_batch(SCHEMA)?;
    Ok(())
}

/// Marks an agent's rows as kept after it (inside `delete_agent`'s transaction).
pub(super) fn forget_agent(conn: &Connection, agent_id: &str) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE spend_daily SET gone = 1 WHERE agent_id = ?1",
        params![agent_id],
    )
}

impl Db {
    /// Adds spend to the ledger, all of it in one transaction.
    pub fn ledger_add(&self, rows: &[(LedgerKey, LedgerDelta)]) -> anyhow::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO spend_daily
                    (day, agent_id, account_id, model, provider, custom_agent_id, project_path,
                     usd, tokens, turns)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(day, agent_id, account_id, model) DO UPDATE SET
                    usd = usd + excluded.usd,
                    tokens = tokens + excluded.tokens,
                    turns = turns + excluded.turns,
                    project_path = excluded.project_path",
            )?;
            for (k, d) in rows {
                stmt.execute(params![
                    k.day,
                    k.agent_id,
                    k.account_id,
                    k.model,
                    k.provider,
                    k.custom_agent_id,
                    k.project_path,
                    d.usd,
                    d.tokens,
                    d.turns,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Spend per day from `since` (a `YYYY-MM-DD` local date, inclusive; None: everything),
    /// agents folded together, oldest day first.
    pub fn usage_rows(&self, since: Option<&str>) -> anyhow::Result<Vec<UsageRow>> {
        let conn = self.reader.lock();
        let mut stmt = conn.prepare(
            "SELECT day, provider, account_id, custom_agent_id, project_path, model, gone,
                    SUM(usd), SUM(tokens), SUM(turns)
             FROM spend_daily
             WHERE ?1 IS NULL OR day >= ?1
             GROUP BY day, provider, account_id, custom_agent_id, project_path, model, gone
             ORDER BY day, provider, account_id, project_path, model",
        )?;
        let rows = stmt.query_map(params![since], |r| {
            let custom: String = r.get(3)?;
            let model: String = r.get(5)?;
            Ok(UsageRow {
                day: r.get(0)?,
                provider: r.get(1)?,
                account_id: r.get(2)?,
                custom_agent_id: (!custom.is_empty()).then_some(custom),
                project_path: r.get(4)?,
                model: (!model.is_empty()).then_some(model),
                deleted: r.get(6)?,
                usd: r.get(7)?,
                tokens: r.get::<_, f64>(8)?.round() as i64,
                turns: r.get(9)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// What the deleted agents of `project` spent (the live ones keep their own totals).
    pub fn gone_spend(&self, project: &str) -> anyhow::Result<GoneSpend> {
        let conn = self.reader.lock();
        let spend = conn.query_row(
            "SELECT COALESCE(SUM(usd), 0), COALESCE(SUM(tokens), 0), COALESCE(SUM(turns), 0)
             FROM spend_daily WHERE project_path = ?1 AND gone = 1",
            params![project],
            |r| {
                Ok(GoneSpend {
                    usd: r.get(0)?,
                    tokens: r.get(1)?,
                    turns: r.get::<_, i64>(2)? as f64,
                })
            },
        )?;
        Ok(spend)
    }

    /// A project folder moved: its ledger rows follow.
    pub fn ledger_move_project(&self, old: &str, new: &str) -> anyhow::Result<()> {
        self.conn.lock().execute(
            "UPDATE spend_daily SET project_path = ?2 WHERE project_path = ?1",
            params![old, new],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(day: &str, agent: &str, model: &str) -> LedgerKey {
        LedgerKey {
            day: day.into(),
            agent_id: agent.into(),
            account_id: "acc".into(),
            model: model.into(),
            provider: "claude".into(),
            custom_agent_id: String::new(),
            project_path: "/work/app".into(),
        }
    }

    fn delta(usd: f64, tokens: f64, turns: i64) -> LedgerDelta {
        LedgerDelta { usd, tokens, turns }
    }

    #[test]
    fn adds_up_per_day_and_model_and_keeps_deleted_agents() {
        let dir = crate::testutil::scratch("ledger");
        let db = Db::open(&dir.join("armada.db")).unwrap();
        db.ledger_add(&[
            (key("2026-12-01", "a", "Opus"), delta(1.0, 100.0, 1)),
            (key("2026-12-01", "b", "Opus"), delta(0.5, 50.0, 0)),
            (key("2026-12-02", "a", ""), delta(0.25, 10.0, 2)),
        ])
        .unwrap();
        db.ledger_add(&[(key("2026-12-01", "a", "Opus"), delta(1.0, 100.0, 1))])
            .unwrap();

        let rows = db.usage_rows(None).unwrap();
        assert_eq!(rows.len(), 2, "{rows:?}");
        assert_eq!(rows[0].day, "2026-12-01");
        assert_eq!(rows[0].model.as_deref(), Some("Opus"));
        assert_eq!(rows[0].usd, 2.5);
        assert_eq!(rows[0].tokens, 250);
        assert_eq!(rows[0].turns, 2);
        assert_eq!(rows[1].model, None);
        assert_eq!(db.usage_rows(Some("2026-12-02")).unwrap().len(), 1);

        // Deleting an agent keeps its spend, marked as from a deleted agent.
        assert_eq!(db.gone_spend("/work/app").unwrap(), GoneSpend::default());
        db.delete_agent("a").unwrap();
        let gone = db.gone_spend("/work/app").unwrap();
        assert_eq!((gone.usd, gone.tokens, gone.turns), (2.25, 210.0, 4.0));
        let rows = db.usage_rows(None).unwrap();
        assert_eq!(rows.iter().filter(|r| r.deleted).count(), 2, "{rows:?}");
        assert_eq!(rows.iter().map(|r| r.usd).sum::<f64>(), 2.75);

        db.ledger_move_project("/work/app", "/work/renamed")
            .unwrap();
        assert_eq!(db.gone_spend("/work/app").unwrap(), GoneSpend::default());
        assert_eq!(db.gone_spend("/work/renamed").unwrap().usd, 2.25);
    }

    #[test]
    fn a_database_from_before_the_ledger_opens_and_reads_empty() {
        let path = crate::testutil::scratch("ledger-old").join("armada.db");
        Db::open(&path).unwrap();
        // A database from before the ledger: the table doesn't exist yet.
        Connection::open(&path)
            .unwrap()
            .execute_batch("DROP TABLE spend_daily")
            .unwrap();
        let db = Db::open(&path).unwrap();
        assert!(db.usage_rows(None).unwrap().is_empty());
        db.delete_agent("nobody").unwrap();
    }
}
