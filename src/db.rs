use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use rusqlite::{params, Connection};

/// word_state 테이블의 행 하나 — "마지막으로 손댔을 때의 값"만 들고 있는 순수 데이터.
/// 증가/감쇠/제거 판단은 여기 없고 전부 worker.rs가 바깥에서 함(아이템은 스스로 아무것도 안 함).
#[derive(Clone)]
pub struct StoredWordState {
    pub text: String,
    pub value: f32,
    pub last_touch_at: i64,
    pub embedding: Vec<f32>,
}

pub struct Db {
    conn: Connection,
}

impl Db {
    pub fn open_default() -> Result<Self> {
        let dir = dirs::data_local_dir()
            .ok_or_else(|| anyhow::anyhow!("표준 데이터 폴더를 찾을 수 없음"))?
            .join("the_note");
        std::fs::create_dir_all(&dir)?;
        Self::open(&dir.join("the_note.db"))
    }

    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS committed_items (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                text TEXT NOT NULL,
                committed_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS word_state (
                text TEXT PRIMARY KEY,
                value REAL NOT NULL,
                last_touch_at INTEGER NOT NULL,
                embedding BLOB NOT NULL
            );",
        )?;
        Ok(Self { conn })
    }

    pub fn load_committed_items(&self) -> Result<Vec<(String, i64)>> {
        let mut stmt =
            self.conn.prepare("SELECT text, committed_at FROM committed_items ORDER BY id ASC")?;
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn load_word_states(&self) -> Result<HashMap<String, StoredWordState>> {
        let mut stmt =
            self.conn.prepare("SELECT text, value, last_touch_at, embedding FROM word_state")?;
        let rows = stmt.query_map([], |row| {
            let text: String = row.get(0)?;
            let value: f32 = row.get(1)?;
            let last_touch_at: i64 = row.get(2)?;
            let blob: Vec<u8> = row.get(3)?;
            Ok((text, value, last_touch_at, blob))
        })?;

        let mut map = HashMap::new();
        for row in rows {
            let (text, value, last_touch_at, blob) = row?;
            let embedding = bytes_to_f32_vec(&blob);
            map.insert(text.clone(), StoredWordState { text, value, last_touch_at, embedding });
        }
        Ok(map)
    }

    pub fn insert_committed_item(&self, text: &str, committed_at: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO committed_items (text, committed_at) VALUES (?1, ?2)",
            params![text, committed_at],
        )?;
        Ok(())
    }

    pub fn upsert_word_state(&self, state: &StoredWordState) -> Result<()> {
        let blob = f32_vec_to_bytes(&state.embedding);
        self.conn.execute(
            "INSERT INTO word_state (text, value, last_touch_at, embedding)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(text) DO UPDATE SET
                value = excluded.value,
                last_touch_at = excluded.last_touch_at,
                embedding = excluded.embedding",
            params![state.text, state.value, state.last_touch_at, blob],
        )?;
        Ok(())
    }

    pub fn delete_word(&self, text: &str) -> Result<()> {
        self.conn.execute("DELETE FROM committed_items WHERE text = ?1", params![text])?;
        self.conn.execute("DELETE FROM word_state WHERE text = ?1", params![text])?;
        Ok(())
    }
}

fn f32_vec_to_bytes(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_le_bytes()).collect()
}

fn bytes_to_f32_vec(bytes: &[u8]) -> Vec<f32> {
    bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}