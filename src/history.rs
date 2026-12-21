//! Historial permanente (opcional): un archivo SQLite con los números de cada repo y día.
//!
//! GitHub olvida el tráfico a los 14 días; aquí se queda. De cada repo solo se guarda su id numérico, que no
//! cambia aunque cambie de nombre: ni nombres, ni usuarios, ni tokens. Lo que GitHub no dio se queda sin fila
//! o a `NULL`, nunca a 0.

use crate::github::Report;
use rusqlite::{params, Connection, Row, TransactionBehavior};
use serde::Serialize;
use std::{
    error::Error,
    path::Path,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

/// Versión del formato del archivo (`user_version` de SQLite).
const VERSION: i64 = 1;

/// Un día del historial, sumado entre los repos pedidos. `None` = no se sabe.
#[derive(Serialize, Default, Debug, PartialEq)]
pub struct HistoryDay {
    pub day: String,
    pub clones: Option<u64>,
    pub clone_uniques: Option<u64>,
    pub views: Option<u64>,
    pub view_uniques: Option<u64>,
    /// Cuántos de los repos pedidos tienen clones o visitas conocidos ese día.
    pub clone_repos: u64,
    pub view_repos: u64,
}

#[derive(Clone)]
pub struct History(Arc<Mutex<Connection>>);

impl History {
    pub fn open(path: &Path) -> Result<Self, Box<dyn Error>> {
        let mut db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        prepare(&mut db)?;
        Ok(Self(Arc::new(Mutex::new(db))))
    }

    pub async fn save(&self, report: Arc<Report>) -> Result<(), String> {
        self.run(move |db| save(db, &report)).await
    }

    pub async fn days(&self, ids: Vec<u64>) -> Result<Vec<HistoryDay>, String> {
        self.run(move |db| days(db, &ids)).await
    }

    /// SQLite bloquea el hilo que lo usa, así que va en los hilos que Tokio reserva para eso.
    async fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T, String> {
        let db = self.0.clone();
        tokio::task::spawn_blocking(move || {
            f(&mut db.lock().unwrap_or_else(PoisonError::into_inner))
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
    }
}

/// Crea la tabla si hace falta. Siempre escribe algo, para enterarse al arrancar de que no se puede.
fn prepare(db: &mut Connection) -> Result<(), Box<dyn Error>> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version > VERSION {
        return Err("lo creó una versión más nueva de RepoRadar".into());
    }
    tx.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS days (
            repo_id INTEGER NOT NULL,
            day TEXT NOT NULL, -- AAAA-MM-DD en UTC, como lo da GitHub
            clones INTEGER,
            clone_uniques INTEGER,
            views INTEGER,
            view_uniques INTEGER,
            PRIMARY KEY (repo_id, day)
        ) WITHOUT ROWID;
        PRAGMA user_version = {VERSION};"
    ))?;
    tx.commit()?;
    Ok(())
}

/// El número de un día solo puede crecer mientras GitHub lo completa, así que se queda el mayor:
/// una lectura antigua o a medias no rebaja lo guardado.
fn upsert(count: &str, uniques: &str) -> String {
    format!(
        "INSERT INTO days (repo_id, day, {count}, {uniques}) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (repo_id, day) DO UPDATE SET
            {count} = max(ifnull({count}, 0), excluded.{count}),
            {uniques} = max(ifnull({uniques}, 0), excluded.{uniques})"
    )
}

fn save(db: &mut Connection, report: &Report) -> rusqlite::Result<()> {
    let tx = db.transaction()?;
    {
        let mut clones = tx.prepare(&upsert("clones", "clone_uniques"))?;
        let mut views = tx.prepare(&upsert("views", "view_uniques"))?;
        for repo in &report.repos {
            for (sql, days) in [
                (&mut clones, &repo.clone_days),
                (&mut views, &repo.view_days),
            ] {
                for d in days {
                    let Some(day) = d.timestamp.get(..10) else {
                        continue;
                    };
                    sql.execute(params![
                        repo.id as i64,
                        day,
                        d.count as i64,
                        d.uniques as i64
                    ])?;
                }
            }
        }
    }
    tx.commit()
}

/// Días guardados de esos repos, en orden. En SQL, sumar solo `NULL` da `NULL`: lo desconocido sigue siéndolo.
fn days(db: &Connection, ids: &[u64]) -> rusqlite::Result<Vec<HistoryDay>> {
    let known = |r: &Row, i: usize| -> rusqlite::Result<Option<u64>> {
        Ok(r.get::<_, Option<i64>>(i)?.map(|v| v as u64))
    };
    db.prepare(
        "SELECT day, sum(clones), sum(clone_uniques), sum(views), sum(view_uniques),
                count(clones), count(views)
         FROM days WHERE repo_id IN (SELECT value FROM json_each(?1))
         GROUP BY day ORDER BY day",
    )?
    .query_map([serde_json::json!(ids).to_string()], |r| {
        Ok(HistoryDay {
            day: r.get(0)?,
            clones: known(r, 1)?,
            clone_uniques: known(r, 2)?,
            views: known(r, 3)?,
            view_uniques: known(r, 4)?,
            clone_repos: known(r, 5)?.unwrap_or(0),
            view_repos: known(r, 6)?.unwrap_or(0),
        })
    })?
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::{Day, Repo};

    fn db() -> Connection {
        let mut db = Connection::open_in_memory().unwrap();
        prepare(&mut db).unwrap();
        db
    }

    fn list(days: &[(&str, u64, u64)]) -> Vec<Day> {
        days.iter()
            .map(|&(day, count, uniques)| Day {
                timestamp: format!("{day}T00:00:00Z"),
                count,
                uniques,
            })
            .collect()
    }

    fn read(id: u64, clones: &[(&str, u64, u64)], views: &[(&str, u64, u64)]) -> Report {
        Report {
            repos: vec![Repo {
                id,
                clone_days: list(clones),
                view_days: list(views),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn a_saved_day_grows_but_never_shrinks() {
        let mut db = db();
        for (count, uniques) in [(5, 2), (9, 4), (3, 1)] {
            save(&mut db, &read(1, &[("2026-12-07", count, uniques)], &[])).unwrap();
        }
        let saved = days(&db, &[1]).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(
            (saved[0].clones, saved[0].clone_uniques),
            (Some(9), Some(4))
        );
    }

    #[test]
    fn unknown_is_not_zero() {
        let mut db = db();
        // Las visitas del día 7 no se pudieron leer, el 8 no hubo clones y del 9 no se sabe nada.
        let first = read(
            1,
            &[("2026-12-07", 4, 3), ("2026-12-08", 0, 0)],
            &[("2026-12-08", 2, 1)],
        );
        save(&mut db, &first).unwrap();
        // Una lectura fallida llega sin días y no debe borrar nada.
        save(&mut db, &read(1, &[], &[])).unwrap();

        let saved = days(&db, &[1]).unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!((saved[0].clones, saved[0].views), (Some(4), None));
        assert_eq!((saved[0].clone_repos, saved[0].view_repos), (1, 0));
        assert_eq!((saved[1].clones, saved[1].views), (Some(0), Some(2)));

        // Lo que faltaba se completa cuando por fin se lee.
        save(&mut db, &read(1, &[], &[("2026-12-07", 6, 5)])).unwrap();
        let saved = days(&db, &[1]).unwrap();
        assert_eq!((saved[0].clones, saved[0].views), (Some(4), Some(6)));
    }

    #[test]
    fn adds_up_only_the_repos_asked_for() {
        let mut db = db();
        save(&mut db, &read(1, &[("2026-12-07", 1, 1)], &[])).unwrap();
        save(
            &mut db,
            &read(2, &[("2026-12-07", 10, 5), ("2026-12-08", 20, 6)], &[]),
        )
        .unwrap();
        save(&mut db, &read(3, &[("2026-12-07", 100, 50)], &[])).unwrap();

        let saved = days(&db, &[1, 2]).unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!((saved[0].clones, saved[0].clone_repos), (Some(11), 2));
        assert_eq!((saved[1].clones, saved[1].clone_repos), (Some(20), 1));
        assert!(days(&db, &[]).unwrap().is_empty());
    }

    #[test]
    fn refuses_a_file_from_a_newer_version() {
        let mut db = db();
        db.execute_batch("PRAGMA user_version = 99").unwrap();
        assert!(prepare(&mut db).is_err());
    }
}
