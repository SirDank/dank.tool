use anyhow::Result;
use rusqlite::{Connection, params};
use std::path::Path;

use super::protocol::{Edition, McServer};

pub struct ServerDb {
    conn: Connection,
}

/// Uses `DELETE` journal on network/OneDrive paths to avoid WAL locking corruption.
pub fn preferred_journal_mode(path: &Path) -> &'static str {
    let s = path.to_string_lossy().to_ascii_lowercase();
    let norm = s.replace('/', "\\");
    if norm.starts_with(r"\\") || norm.contains("\\onedrive") {
        "DELETE"
    } else {
        "WAL"
    }
}

impl ServerDb {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        let mode = preferred_journal_mode(path);
        conn.pragma_update(None, "journal_mode", mode)?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        Self::init(conn)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS minecraft_servers (
                ip TEXT NOT NULL,
                port INTEGER NOT NULL,
                edition TEXT NOT NULL,
                version TEXT NOT NULL,
                players_online INTEGER NOT NULL,
                players_max INTEGER NOT NULL,
                latency_ms INTEGER NOT NULL,
                motd TEXT NOT NULL,
                gamemode TEXT,
                map_name TEXT,
                country TEXT,
                city TEXT,
                org TEXT,
                domain TEXT,
                last_checked INTEGER NOT NULL,
                PRIMARY KEY (ip, port, edition)
            );
            CREATE INDEX IF NOT EXISTS idx_mc_edition_last ON minecraft_servers (edition, last_checked DESC);
            CREATE INDEX IF NOT EXISTS idx_mc_edition_latency ON minecraft_servers (edition, latency_ms ASC);
            CREATE INDEX IF NOT EXISTS idx_mc_edition_players ON minecraft_servers (edition, players_online DESC);",
        )?;
        Ok(Self { conn })
    }

    pub fn batch_upsert(&mut self, servers: &[McServer]) -> Result<()> {
        if servers.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO minecraft_servers
                 (ip, port, edition, version, players_online, players_max, latency_ms, motd, gamemode, map_name, country, city, org, domain, last_checked)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)
                 ON CONFLICT(ip, port, edition) DO UPDATE SET
                   version=excluded.version, players_online=excluded.players_online, players_max=excluded.players_max,
                   latency_ms=excluded.latency_ms, motd=excluded.motd, gamemode=excluded.gamemode,
                   map_name=excluded.map_name, country=COALESCE(excluded.country, country),
                   city=COALESCE(excluded.city, city), org=COALESCE(excluded.org, org),
                   domain=COALESCE(excluded.domain, domain), last_checked=excluded.last_checked",
            )?;
            for s in servers {
                stmt.execute(params![
                    s.ip,
                    s.port,
                    s.edition.as_str(),
                    s.version,
                    s.players_online,
                    s.players_max,
                    s.latency_ms,
                    s.motd,
                    s.gamemode,
                    s.map_name,
                    s.country,
                    s.city,
                    s.org,
                    s.domain,
                    s.discovered_at,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn query_recent(
        &self,
        edition: Option<Edition>,
        search: &str,
        limit: usize,
    ) -> Result<Vec<McServer>> {
        let trimmed = search.trim();
        let escaped = trimmed
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_");
        let pattern = format!("%{escaped}%");
        let has_search = !trimmed.is_empty();
        let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<McServer> {
            let ed_s: String = r.get(2)?;
            Ok(McServer {
                ip: r.get(0)?,
                port: r.get(1)?,
                edition: if ed_s == "bedrock" {
                    Edition::Bedrock
                } else {
                    Edition::Java
                },
                version: r.get(3)?,
                players_online: r.get(4)?,
                players_max: r.get(5)?,
                latency_ms: r.get(6)?,
                motd: r.get(7)?,
                gamemode: r.get(8)?,
                map_name: r.get(9)?,
                country: r.get(10)?,
                city: r.get(11)?,
                org: r.get(12)?,
                domain: r.get(13)?,
                discovered_at: r.get(14)?,
            })
        };
        let lim = limit as i64;
        let collected = match (edition, has_search) {
            (Some(ed), false) => {
                let mut stmt = self.conn.prepare_cached(
                    "SELECT ip, port, edition, version, players_online, players_max, latency_ms, motd,
                            gamemode, map_name, country, city, org, domain, last_checked
                     FROM minecraft_servers
                     WHERE edition = ?1
                     ORDER BY last_checked DESC
                     LIMIT ?2",
                )?;
                stmt.query_map(params![ed.as_str(), lim], map_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            }
            (Some(ed), true) => {
                let mut stmt = self.conn.prepare_cached(
                    "SELECT ip, port, edition, version, players_online, players_max, latency_ms, motd,
                            gamemode, map_name, country, city, org, domain, last_checked
                     FROM minecraft_servers
                     WHERE edition = ?1
                       AND (ip LIKE ?2 ESCAPE '\\' OR motd LIKE ?2 ESCAPE '\\' OR version LIKE ?2 ESCAPE '\\' OR org LIKE ?2 ESCAPE '\\')
                     ORDER BY last_checked DESC
                     LIMIT ?3",
                )?;
                stmt.query_map(params![ed.as_str(), pattern, lim], map_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            }
            (None, false) => {
                let mut stmt = self.conn.prepare_cached(
                    "SELECT ip, port, edition, version, players_online, players_max, latency_ms, motd,
                            gamemode, map_name, country, city, org, domain, last_checked
                     FROM minecraft_servers
                     ORDER BY last_checked DESC
                     LIMIT ?1",
                )?;
                stmt.query_map(params![lim], map_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            }
            (None, true) => {
                let mut stmt = self.conn.prepare_cached(
                    "SELECT ip, port, edition, version, players_online, players_max, latency_ms, motd,
                            gamemode, map_name, country, city, org, domain, last_checked
                     FROM minecraft_servers
                     WHERE ip LIKE ?1 ESCAPE '\\' OR motd LIKE ?1 ESCAPE '\\' OR version LIKE ?1 ESCAPE '\\' OR org LIKE ?1 ESCAPE '\\'
                     ORDER BY last_checked DESC
                     LIMIT ?2",
                )?;
                stmt.query_map(params![pattern, lim], map_row)?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            }
        };
        Ok(collected)
    }

    pub fn checkpoint(&self) -> Result<()> {
        self.conn
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_mode_falls_back_on_onedrive_and_unc() {
        assert_eq!(
            preferred_journal_mode(Path::new(r"\\server\share\db.sqlite")),
            "DELETE"
        );
        assert_eq!(
            preferred_journal_mode(Path::new(r"C:\Users\u\OneDrive\data\db.sqlite")),
            "DELETE"
        );
        assert_eq!(
            preferred_journal_mode(Path::new(r"C:\Users\u\AppData\Local\Dankware\db.sqlite")),
            "WAL"
        );
    }

    #[test]
    fn upsert_and_search_round_trip() {
        let mut db = ServerDb::open_in_memory().unwrap();
        let s = McServer {
            ip: "1.2.3.4".into(),
            port: 25565,
            edition: Edition::Java,
            version: "26.4.1".into(),
            players_online: 12,
            players_max: 50,
            latency_ms: 42,
            motd: "Dank Survival".into(),
            gamemode: None,
            map_name: None,
            country: Some("US".into()),
            city: None,
            org: Some("TestHost".into()),
            domain: None,
            discovered_at: 1_700_000_000_000,
        };
        db.batch_upsert(&[s]).unwrap();
        assert_eq!(
            db.query_recent(Some(Edition::Java), "Dank", 10)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            preferred_journal_mode(Path::new("/home/u/OneDrive/data/db.sqlite")),
            "DELETE"
        );
        assert_eq!(
            db.query_recent(Some(Edition::Java), "100%", 10)
                .unwrap()
                .len(),
            0
        );
        assert_eq!(
            db.query_recent(Some(Edition::Bedrock), "", 10)
                .unwrap()
                .len(),
            0
        );
    }
}
