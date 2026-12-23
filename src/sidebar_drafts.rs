//! Local, unsent assistant input. Keep it out of transcript snapshots: changing
//! one character must not serialize the chat history or rewrite image bytes.
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Deserialize)]
#[serde(tag = "part", content = "value", rename_all = "snake_case")]
pub enum Edit {
	Text(String),
	Files(Files),
	Clear,
}

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct Files {
	images: Vec<File>,
	docs: Vec<File>,
}

#[derive(Debug, Deserialize, Serialize)]
struct File {
	data: String,
	#[serde(rename = "mimeType")]
	mime: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	name: Option<String>,
}

pub struct Store(Connection);

impl Store {
	pub fn open(path: &Path) -> anyhow::Result<Self> {
		use std::os::unix::fs::OpenOptionsExt;
		std::fs::create_dir_all(path.parent().expect("profile path"))?;
		std::fs::OpenOptions::new()
			.write(true)
			.create(true)
			.truncate(false)
			.mode(0o600)
			.open(path)?;
		let db = Connection::open(path)?;
		// Saved on every keystroke, on the main thread: a write-ahead log needs
		// no wait for the disk per save, and still survives a crash of the app.
		db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;")?;
		db.execute_batch("CREATE TABLE IF NOT EXISTS drafts(ws TEXT, sid INTEGER, part TEXT, value TEXT NOT NULL, PRIMARY KEY(ws,sid,part)) WITHOUT ROWID;")?;
		Ok(Self(db))
	}

	pub fn edit(&self, ws: &str, sid: u64, edit: Edit) -> anyhow::Result<()> {
		let (part, value) = match edit {
			Edit::Text(text) => ("text", text),
			Edit::Files(files) if files.images.is_empty() && files.docs.is_empty() => ("files", String::new()),
			Edit::Files(files) => ("files", serde_json::to_string(&files)?),
			Edit::Clear => {
				self.0
					.execute("DELETE FROM drafts WHERE ws=? AND sid=?", params![ws, sid as i64])?;
				return Ok(());
			}
		};
		if value.is_empty() {
			self.0.execute(
				"DELETE FROM drafts WHERE ws=? AND sid=? AND part=?",
				params![ws, sid as i64, part],
			)?;
		} else {
			self.0.execute(
				"INSERT OR REPLACE INTO drafts VALUES(?,?,?,?)",
				params![ws, sid as i64, part, value],
			)?;
		}
		Ok(())
	}

	pub fn has(&self, ws: &str, sid: u64) -> rusqlite::Result<bool> {
		self.0.query_row(
			"SELECT EXISTS(SELECT 1 FROM drafts WHERE ws=? AND sid=?)",
			params![ws, sid as i64],
			|r| r.get(0),
		)
	}

	pub fn load(&self, ws: &str, sid: u64) -> anyhow::Result<serde_json::Value> {
		let part = |part: &str| {
			self.0
				.query_row(
					"SELECT value FROM drafts WHERE ws=? AND sid=? AND part=?",
					params![ws, sid as i64, part],
					|r| r.get::<_, String>(0),
				)
				.optional()
		};
		let files: Files = part("files")?
			.map(|s| serde_json::from_str(&s))
			.transpose()?
			.unwrap_or_default();
		Ok(serde_json::json!({"text":part("text")?.unwrap_or_default(),"images":files.images,"docs":files.docs}))
	}

	pub fn reopen(&self, ws: &str, old: u64, new: u64) -> rusqlite::Result<usize> {
		self.0.execute(
			"UPDATE drafts SET sid=? WHERE ws=? AND sid=?",
			params![new as i64, ws, old as i64],
		)
	}

	pub fn forget(&self, ws: &str) -> rusqlite::Result<usize> {
		self.0.execute("DELETE FROM drafts WHERE ws=?", [ws])
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn restart_and_remove_each_part_without_touching_the_other_chat() {
		let path = std::env::temp_dir().join(format!("octoweb-sidebar-draft-{}.sqlite", std::process::id()));
		let files = r#"{"part":"files","value":{"images":[{"data":"aW1hZ2U=","mimeType":"image/png"}],"docs":[{"name":"a.pdf","data":"YQ==","mimeType":"application/pdf"}]}}"#;
		{
			let store = Store::open(&path).unwrap();
			store.edit("work", 7, serde_json::from_str(files).unwrap()).unwrap();
			store.edit("work", 7, Edit::Text("  untrimmed\n".into())).unwrap();
			store.edit("other", 7, Edit::Text("private".into())).unwrap();
		}
		let store = Store::open(&path).unwrap();
		let draft = store.load("work", 7).unwrap();
		assert_eq!(draft["text"], "  untrimmed\n");
		assert_eq!(draft["images"][0]["data"], "aW1hZ2U=");
		assert_eq!(draft["docs"][0]["data"], "YQ==");
		store.reopen("work", 7, 8).unwrap();
		assert!(!store.has("work", 7).unwrap());
		store.edit("work", 8, Edit::Text(String::new())).unwrap();
		assert_eq!(store.load("work", 8).unwrap()["docs"][0]["name"], "a.pdf");
		store.edit("work", 8, Edit::Files(Files::default())).unwrap();
		assert!(!store.has("work", 8).unwrap());
		assert_eq!(store.load("other", 7).unwrap()["text"], "private");
		drop(store);
		std::fs::remove_file(path).unwrap();
	}
}
