//! Local mail store: one SQLite database with an FTS5 index (spec SYN-3,
//! SYN-4). Holds the synced messages of every account, how they thread, and
//! the state servers cannot keep — pins, snoozes, mutes, sender decisions,
//! reminders, drafts, scheduled sends and server actions waiting for a
//! connection. Nothing here prunes; only the user's actions remove rows.
//!
//! `folder` is where a message is on the server as far as octoweb knows:
//! `inbox`, `sent`, or `archive` for anything that left the inbox.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::mail_parse::{normalize_subject, Addr, Attachment, Parsed};

/// Replies with no usable references join a thread with the same subject and
/// a shared participant only within this window.
const SUBJECT_THREAD_WINDOW_SECS: i64 = 30 * 24 * 3600;

pub const INBOX: &str = "inbox";
pub const SENT: &str = "sent";
pub const ARCHIVE: &str = "archive";
/// Reported as spam: on the server's Junk folder, out of the inbox and search.
pub const JUNK: &str = "junk";

/// An explicit clear stays screened; SQL NULL still allows automatic acceptance.
const GATE_SCREENED: &str = "screened";

/// One account as the views need it.
#[derive(Debug, Clone)]
pub struct AccountRef {
	pub key: String,
	/// Every address that is the user's here: the account's own, then its
	/// aliases. Lowercase.
	pub own: Vec<String>,
	/// The one of `own` new mail goes out from.
	pub default_from: String,
	pub gatekeeper: bool,
}

impl AccountRef {
	pub fn owns(&self, addr: &str) -> bool {
		self.own.iter().any(|a| a.eq_ignore_ascii_case(addr))
	}

	/// The message of a conversation a reply answers: the latest from someone
	/// else, or the latest when the user wrote them all.
	pub fn answers<'a>(&self, messages: &'a [MessageView]) -> Option<&'a MessageView> {
		messages
			.iter()
			.rev()
			.find(|m| !self.owns(&m.from.addr))
			.or(messages.last())
	}

	/// The address to answer `m` from (WRT-3): the one it was sent to, in To,
	/// then Cc. With neither (Bcc, a mailing list) the one it was delivered to,
	/// aliases first: providers name the mailbox itself on all its mail.
	pub fn reply_from(&self, m: &MessageView) -> String {
		if self.owns(&m.from.addr) {
			return m.from.addr.to_ascii_lowercase();
		}
		let addressed = m.to.iter().chain(&m.cc).map(|a| &a.addr).find(|a| self.owns(a));
		let delivered = || {
			let (aliases, own): (Vec<_>, Vec<_>) = m
				.delivered_to
				.iter()
				.filter(|a| self.owns(a))
				.partition(|a| **a != self.own[0]);
			aliases.into_iter().chain(own).next()
		};
		addressed
			.or_else(delivered)
			.map_or_else(|| self.default_from.clone(), |a| a.to_ascii_lowercase())
	}
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ThreadRow {
	pub account: String,
	pub thread: String,
	pub subject: String,
	/// Latest sender who is not the account itself, else the latest sender.
	pub from_name: String,
	pub from_addr: String,
	pub count: usize,
	pub unread: bool,
	pub date: i64,
	pub preview: String,
	/// The latest message is the account's own: the user wrote last.
	pub mine: bool,
	pub attachment: bool,
	pub pinned: bool,
	pub muted: bool,
	pub class: &'static str,
	/// `snooze` or `reminder` when the thread came back on its own.
	pub returned: Option<String>,
	pub remind_at: Option<i64>,
	pub summary: Option<String>,
	/// Domain whose logo stands for the sender (`mail_parse::brand`).
	pub brand: Option<String>,
	/// Sort key: latest activity, or when it came back.
	pub key: i64,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct SenderGroup {
	pub name: String,
	pub addr: String,
	pub unread: usize,
	pub threads: Vec<ThreadRow>,
}

#[derive(Debug, Default, Serialize, PartialEq)]
pub struct InboxView {
	pub new_senders: Vec<ThreadRow>,
	pub important: Vec<ThreadRow>,
	pub other: Vec<SenderGroup>,
	pub next_snooze: Option<i64>,
	pub unread_important: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct MessageView {
	pub id: i64,
	pub message_id: String,
	pub folder: String,
	pub uid: Option<u32>,
	pub from: Addr,
	pub reply_to: Option<Addr>,
	pub to: Vec<Addr>,
	pub cc: Vec<Addr>,
	#[serde(skip)]
	pub delivered_to: Vec<String>,
	pub subject: String,
	pub date: i64,
	pub text: Option<String>,
	pub html: Option<String>,
	pub attachments: Vec<Attachment>,
	pub body_loaded: bool,
	pub seen: bool,
	pub parents: Vec<String>,
	pub brand: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize)]
pub struct ThreadState {
	pub pinned: bool,
	pub muted: bool,
	pub snooze_until: Option<i64>,
	pub returned: Option<String>,
	pub returned_at: Option<i64>,
	pub remind_at: Option<i64>,
	pub summary: Option<String>,
}

/// A message to move or flag on the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct ServerRef {
	pub uid: Option<u32>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub uid_validity: Option<u32>,
	pub folder: String,
	pub message_id: String,
}

#[derive(Debug, Clone)]
pub struct Outgoing {
	pub id: i64,
	pub account: String,
	pub raw: Vec<u8>,
	pub send_at: i64,
	pub remind_after: Option<i64>,
	pub message_id: String,
	pub recipients: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct QueuedAction {
	pub id: i64,
	pub kind: String,
	pub refs: Vec<ServerRef>,
	pub copy: Option<CopyProgress>,
}

/// A COPY is not idempotent. Only a confirmed copy permits source deletion.
#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub enum CopyProgress {
	Started,
	Copied {
		mailbox: String,
		validity: u32,
		uids: Vec<u32>,
	},
}

impl ServerRef {
	/// IDs invented for messages without a Message-ID are never searchable headers.
	pub fn synthetic_uid(&self, account: &str) -> Option<(u32, Option<u32>, &str)> {
		let (id, owner) = self.message_id.rsplit_once('@')?;
		if owner != account {
			return None;
		}
		let (numbers, folder) = id.rsplit_once('.')?;
		if !matches!(folder, INBOX | SENT | ARCHIVE | JUNK) {
			return None;
		}
		let (uid, generation) = match numbers.split_once('.') {
			Some((uid, validity)) => {
				let validity = validity.split_once(':').map_or(validity, |(v, _)| v);
				(uid, Some(validity.parse::<u32>().ok().filter(|v| *v != 0)?))
			}
			None => (numbers, None),
		};
		Some((uid.parse::<u32>().ok().filter(|u| *u != 0)?, generation, folder))
	}
}

pub struct Store {
	conn: Connection,
	action_revisions: RefCell<HashMap<String, u64>>,
	inbox_retries: RefCell<HashMap<String, (u32, Weak<InboxRetryObservation>)>>,
}

/// Records actions and maintenance results that a live retry must not overwrite.
#[derive(Debug, Default)]
pub struct InboxRetryObservation {
	superseded: AtomicBool,
	affected_ids: Mutex<HashSet<String>>,
}

impl InboxRetryObservation {
	pub fn superseded(&self) -> bool {
		self.superseded.load(Ordering::Relaxed)
	}

	pub fn affects(&self, id: &str) -> bool {
		self.affected_ids.lock().unwrap().contains(id)
	}
}

/// A thread's message, as much as its inbox row needs.
struct RowMessage {
	subject: String,
	from_name: String,
	from_addr: String,
	date: i64,
	preview: String,
	attachments: String,
	bulk: bool,
	seen: bool,
	folder: String,
	brand: Option<String>,
}

/// What `insert` did with a synced message.
#[derive(Debug, PartialEq, Eq)]
pub struct Inserted {
	pub id: i64,
	pub thread: String,
	pub new: bool,
}

impl Store {
	pub fn open(path: &Path) -> rusqlite::Result<Self> {
		if let Some(dir) = path.parent() {
			let _ = std::fs::create_dir_all(dir);
		}
		let conn = Connection::open(path)?;
		conn.pragma_update(None, "journal_mode", "WAL")?;
		let store = Self {
			conn,
			action_revisions: RefCell::default(),
			inbox_retries: RefCell::default(),
		};
		store.migrate()?;
		Ok(store)
	}

	#[cfg(test)]
	pub fn in_memory() -> Self {
		let store = Self {
			conn: Connection::open_in_memory().unwrap(),
			action_revisions: RefCell::default(),
			inbox_retries: RefCell::default(),
		};
		store.migrate().unwrap();
		store
	}

	fn migrate(&self) -> rusqlite::Result<()> {
		self.conn.execute_batch(
			"CREATE TABLE IF NOT EXISTS messages(
                id INTEGER PRIMARY KEY,
                account TEXT NOT NULL,
                folder TEXT NOT NULL,
                uid INTEGER,
                message_id TEXT NOT NULL,
                thread TEXT NOT NULL,
                parents TEXT NOT NULL,
                subject TEXT NOT NULL,
                nsubject TEXT NOT NULL,
                from_name TEXT NOT NULL,
                from_addr TEXT NOT NULL,
                reply_to TEXT,
                to_json TEXT NOT NULL,
                cc_json TEXT NOT NULL,
                date INTEGER NOT NULL,
                preview TEXT NOT NULL,
                text TEXT,
                html TEXT,
                attachments TEXT NOT NULL,
                body INTEGER NOT NULL,
                bulk INTEGER NOT NULL,
                seen INTEGER NOT NULL,
                UNIQUE(account, message_id)
            );
            CREATE INDEX IF NOT EXISTS messages_thread ON messages(account, thread);
            CREATE INDEX IF NOT EXISTS messages_folder ON messages(account, folder, uid);
            CREATE INDEX IF NOT EXISTS messages_subject ON messages(account, nsubject, date);
            CREATE VIRTUAL TABLE IF NOT EXISTS fts USING fts5(
                subject, people, body, tokenize = 'unicode61 remove_diacritics 2'
            );
            CREATE TABLE IF NOT EXISTS threads(
                account TEXT NOT NULL,
                thread TEXT NOT NULL,
                pinned INTEGER NOT NULL DEFAULT 0,
                muted INTEGER NOT NULL DEFAULT 0,
                snooze_until INTEGER,
                returned TEXT,
                returned_at INTEGER,
                remind_at INTEGER,
                remind_since INTEGER,
                summary TEXT,
                done TEXT,
                PRIMARY KEY(account, thread)
            );
            CREATE TABLE IF NOT EXISTS senders(
                account TEXT NOT NULL,
                addr TEXT NOT NULL,
                class TEXT,
                gate TEXT,
                images INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY(account, addr)
            );
            CREATE TABLE IF NOT EXISTS folders(
                account TEXT NOT NULL,
                folder TEXT NOT NULL,
                uidvalidity INTEGER NOT NULL,
                PRIMARY KEY(account, folder)
            );
            CREATE TABLE IF NOT EXISTS inbox_search_senders(
                account TEXT NOT NULL,
                uidvalidity INTEGER NOT NULL,
                uid INTEGER NOT NULL,
                addr TEXT NOT NULL,
                PRIMARY KEY(account, uidvalidity, uid)
            );
            CREATE TABLE IF NOT EXISTS outbox(
                id INTEGER PRIMARY KEY,
                account TEXT NOT NULL,
                raw BLOB NOT NULL,
                send_at INTEGER NOT NULL,
                remind_after INTEGER,
                thread TEXT,
                message_id TEXT NOT NULL,
                recipients TEXT NOT NULL,
                error TEXT,
                draft TEXT
            );
            CREATE TABLE IF NOT EXISTS drafts(
                key TEXT PRIMARY KEY,
                json TEXT NOT NULL,
                updated INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS actions(
                id INTEGER PRIMARY KEY,
                account TEXT NOT NULL,
                kind TEXT NOT NULL,
                refs TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS meta(
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );",
		)?;
		// Added later: older stores gain the column, empty until mail resyncs.
		if self.conn.prepare("SELECT brand FROM messages LIMIT 0").is_err() {
			self.conn.execute_batch("ALTER TABLE messages ADD COLUMN brand TEXT")?;
		}
		// Added later: mail stored before it is answered from its To and Cc alone.
		if self.conn.prepare("SELECT delivered_to FROM messages LIMIT 0").is_err() {
			self.conn
				.execute_batch("ALTER TABLE messages ADD COLUMN delivered_to TEXT NOT NULL DEFAULT '[]'")?;
		}
		// Added later too: a message queued before it has no draft to come back as.
		if self.conn.prepare("SELECT draft FROM outbox LIMIT 0").is_err() {
			self.conn.execute_batch("ALTER TABLE outbox ADD COLUMN draft TEXT")?;
		}
		if self.conn.prepare("SELECT sync_next FROM folders LIMIT 0").is_err() {
			self.conn
				.execute_batch("ALTER TABLE folders ADD COLUMN sync_next INTEGER")?;
		}
		if self.conn.prepare("SELECT sync_mailbox FROM folders LIMIT 0").is_err() {
			self.conn
				.execute_batch("ALTER TABLE folders ADD COLUMN sync_mailbox TEXT")?;
		}
		if self.conn.prepare("SELECT stale_uid FROM messages LIMIT 0").is_err() {
			self.conn
				.execute_batch("ALTER TABLE messages ADD COLUMN stale_uid INTEGER NOT NULL DEFAULT 0")?;
		}
		if self.conn.prepare("SELECT copy_progress FROM actions LIMIT 0").is_err() {
			self.conn
				.execute_batch("ALTER TABLE actions ADD COLUMN copy_progress TEXT")?;
		}
		// Old Undo and an implicit decision both used NULL. Preserve existing
		// rows on initialized accounts rather than risk undoing a user's choice.
		let tx = self.conn.unchecked_transaction()?;
		if tx.execute(
			"INSERT OR IGNORE INTO meta VALUES('gatekeeper_explicit_clear_v1', '1')",
			[],
		)? != 0
		{
			tx.execute(
				"UPDATE senders SET gate = ?1 WHERE gate IS NULL
				 AND EXISTS (SELECT 1 FROM meta WHERE key = 'gk:' || senders.account)",
				[GATE_SCREENED],
			)?;
		}
		tx.commit()?;
		Ok(())
	}

	// ── Sync ────────────────────────────────────────────────────────────────

	pub fn uidvalidity(&self, account: &str, folder: &str) -> Option<u32> {
		self.conn
			.query_row(
				"SELECT uidvalidity FROM folders WHERE account = ?1 AND folder = ?2",
				params![account, folder],
				|r| r.get(0),
			)
			.optional()
			.expect("folders query")
	}

	/// Resolve an unversioned reference only while it still matches a cached message.
	pub fn bound_uid_validity(&self, account: &str, r: &ServerRef) -> Option<u32> {
		let uid = r.uid?;
		if let Some((synthetic_uid, generation, folder)) = r.synthetic_uid(account) {
			if synthetic_uid != uid || folder != r.folder {
				return None;
			}
			if let Some(generation) = generation {
				// Optimistic moves clear the cached UID. The generated identity still
				// names that original UID, but only in the original generation.
				return (self.uidvalidity(account, folder) == Some(generation)
					&& self.thread_of(account, &r.message_id).is_some())
				.then_some(generation);
			}
		}
		self.conn
			.query_row(
				"SELECT f.uidvalidity FROM messages m JOIN folders f USING (account, folder)
                 WHERE m.account = ?1 AND m.folder = ?2 AND m.uid = ?3 AND m.message_id = ?4",
				params![account, r.folder, uid, r.message_id],
				|row| row.get(0),
			)
			.optional()
			.expect("current UID binding")
	}

	/// Reset UID bindings and the checkpoint together when the server reuses UIDs.
	/// Keep the messages themselves so refetch by Message-ID preserves thread state.
	pub fn sync_checkpoint(&self, account: &str, folder: &str, server: &str, validity: u32) -> (Option<u32>, bool) {
		let tx = self.conn.unchecked_transaction().expect("begin UID validity update");
		let old: Option<(u32, Option<String>, Option<u32>)> = tx
			.query_row(
				"SELECT uidvalidity, sync_mailbox, sync_next FROM folders WHERE account = ?1 AND folder = ?2",
				params![account, folder],
				|r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
			)
			.optional()
			.expect("read sync checkpoint");
		// Legacy Sent UIDs have no recorded physical mailbox, unlike the fixed Inbox.
		let reset = old
			.as_ref()
			.is_some_and(|(v, name, _)| *v != validity || name.as_deref().map_or(folder == SENT, |n| n != server));
		let checkpoint = match old {
			Some((_, Some(_), checkpoint)) if !reset => checkpoint,
			_ => {
				if reset {
					tx.execute(
						"UPDATE messages SET stale_uid = 1, uid = NULL
                         WHERE account = ?1 AND folder = ?2 AND uid IS NOT NULL",
						params![account, folder],
					)
					.expect("reset UIDs");
					if folder == INBOX {
						tx.execute("DELETE FROM meta WHERE key = ?1", [format!("initial_inbox:{account}")])
							.expect("reset initial Inbox bound");
						tx.execute("DELETE FROM inbox_search_senders WHERE account = ?1", [account])
							.expect("reset Inbox search evidence");
					}
				}
				tx.execute(
					"INSERT INTO folders(account, folder, uidvalidity, sync_mailbox) VALUES(?1, ?2, ?3, ?4)
                     ON CONFLICT(account, folder) DO UPDATE SET uidvalidity = excluded.uidvalidity,
                         sync_mailbox = excluded.sync_mailbox, sync_next = NULL",
					params![account, folder, validity, server],
				)
				.expect("set UID validity");
				None
			}
		};
		tx.commit().expect("commit UID validity update");
		if reset {
			if folder == INBOX {
				self.invalidate_inbox_retry(account);
			}
			self.bump_action_revision(account);
		}
		(checkpoint, reset)
	}

	pub fn sync_identity_matches(&self, account: &str, folder: &str, mailbox: &str, validity: u32) -> bool {
		self.conn
			.query_row(
				"SELECT EXISTS(SELECT 1 FROM folders WHERE account = ?1 AND folder = ?2
                 AND sync_mailbox = ?3 AND uidvalidity = ?4)",
				params![account, folder, mailbox, validity],
				|row| row.get(0),
			)
			.expect("check selected mailbox identity")
	}

	pub fn stale_message_ids(&self, account: &str, folder: &str) -> Vec<String> {
		let mut stmt = self.conn.prepare_cached(
			"SELECT message_id FROM messages WHERE account = ?1 AND folder = ?2 AND uid IS NULL AND stale_uid = 1 ORDER BY id",
		).expect("stale message IDs");
		stmt.query_map(params![account, folder], |row| row.get(0))
			.expect("query stale message IDs")
			.map(|row| row.expect("stale message ID"))
			.collect()
	}

	/// Synthetic IDs identify an old UID binding, not searchable server content.
	pub fn archive_stale_synthetic(&self, account: &str, folder: &str) -> bool {
		let stale = self.stale_message_ids(account, folder);
		if stale.is_empty() {
			return false;
		}
		let pending = self.pending_ids(account);
		let tx = self.conn.unchecked_transaction().expect("begin synthetic UID archival");
		let mut changed = false;
		for message_id in stale {
			let reference = ServerRef {
				uid: None,
				uid_validity: None,
				folder: folder.into(),
				message_id,
			};
			if reference.synthetic_uid(account).is_some() && !pending.contains(&reference.message_id) {
				changed |= self.repair_stale_uid(account, folder, &reference.message_id, None);
			}
		}
		tx.commit().expect("commit synthetic UID archival");
		changed
	}

	/// Finish a verified rebind (or absence) only if delivery has not rebound it already.
	pub fn repair_stale_uid(&self, account: &str, folder: &str, id: &str, binding: Option<(u32, bool)>) -> bool {
		let (target, uid, seen) = match binding {
			Some((uid, seen)) => (folder, Some(uid), Some(seen)),
			None => (ARCHIVE, None, None),
		};
		self.conn
			.execute(
				"UPDATE messages SET stale_uid = 0, folder = ?4, uid = ?5, seen = COALESCE(?6, seen)
             WHERE account = ?1 AND folder = ?2 AND message_id = ?3 AND stale_uid = 1 AND uid IS NULL",
				params![account, folder, id, target, uid, seen],
			)
			.expect("repair stale UID")
			!= 0
	}

	/// Only advance after the entire range below next was durably ingested.
	pub fn advance_sync_checkpoint(&self, account: &str, folder: &str, validity: u32, next: u32) {
		self.conn
			.execute(
				"UPDATE folders SET sync_next = ?4 WHERE account = ?1 AND folder = ?2 AND uidvalidity = ?3
             AND (sync_next IS NULL OR sync_next < ?4)",
				params![account, folder, validity, next],
			)
			.expect("advance sync checkpoint");
	}

	/// With no date filter, only load local UIDs in the requested new-mail range.
	pub fn sync_uids(&self, account: &str, folder: &str, lower: u32, upper: u32, since: Option<i64>) -> Vec<u32> {
		let mut stmt = self
			.conn
			.prepare_cached(
				"SELECT uid FROM messages WHERE account = ?1 AND folder = ?2 AND uid BETWEEN ?3 AND ?4
             AND (?5 IS NULL OR date >= ?5) ORDER BY uid",
			)
			.expect("sync UIDs");
		stmt.query_map(params![account, folder, lower, upper, since], |r| r.get(0))
			.expect("sync UIDs")
			.map(|row| row.expect("sync UID row"))
			.collect()
	}

	/// Message ids an unfinished server action still has to move; sync must
	/// not put them back where they were.
	pub fn pending_ids(&self, account: &str) -> HashSet<String> {
		self.actions(account)
			.into_iter()
			.filter(|a| a.kind != "refresh_flags")
			.flat_map(|a| a.refs.into_iter().map(|r| r.message_id))
			.collect()
	}

	/// The retry worker owns the token. Cancellation drops it without taking the store lock.
	pub fn observe_inbox_retry(&self, account: &str, uid: u32) -> Arc<InboxRetryObservation> {
		let observation = Arc::new(InboxRetryObservation {
			// Include flag refreshes, which do not block normal delivery.
			affected_ids: Mutex::new(
				self.actions(account)
					.into_iter()
					.flat_map(|action| action.refs)
					.map(|r| r.message_id)
					.collect(),
			),
			..InboxRetryObservation::default()
		});
		let previous = self
			.inbox_retries
			.borrow_mut()
			.insert(account.to_owned(), (uid, Arc::downgrade(&observation)));
		if let Some(previous) = previous.and_then(|(_, token)| token.upgrade()) {
			previous.superseded.store(true, Ordering::Relaxed);
		}
		observation
	}

	pub fn note_inbox_reconciliation(&self, account: &str, seen: &[(u32, bool)], gone: &[u32]) {
		self.supersede_inbox_retry(account, |uid| {
			seen.iter().any(|&(seen_uid, _)| seen_uid == uid) || gone.contains(&uid)
		});
	}

	/// An unfiltered delivery scan can confirm absence even for an uncached UID.
	pub fn note_inbox_scan(&self, account: &str, range: std::ops::RangeInclusive<u32>, found: &[u32]) {
		self.supersede_inbox_retry(account, |uid| {
			range.contains(&uid) && found.binary_search(&uid).is_err()
		});
	}

	fn supersede_inbox_retry(&self, account: &str, matches: impl FnOnce(u32) -> bool) {
		if let Some((uid, token)) = self.inbox_retries.borrow().get(account) {
			if matches(*uid) {
				if let Some(observation) = token.upgrade() {
					observation.superseded.store(true, Ordering::Relaxed);
				}
			}
		}
	}

	fn invalidate_inbox_retry(&self, account: &str) {
		if let Some(observation) = self
			.inbox_retries
			.borrow_mut()
			.remove(account)
			.and_then(|(_, token)| token.upgrade())
		{
			observation.superseded.store(true, Ordering::Relaxed);
		}
	}

	pub fn note_inbox_repair(&self, account: &str, id: &str) {
		if let Some((_, token)) = self.inbox_retries.borrow().get(account) {
			// Delivery updates by Message-ID even when the repaired UID differs.
			if let Some(observation) = token.upgrade() {
				observation.affected_ids.lock().unwrap().insert(id.to_owned());
			}
		}
	}

	pub fn action_revision(&self, account: &str) -> u64 {
		self.action_revisions.borrow().get(account).copied().unwrap_or(0)
	}

	fn bump_action_revision(&self, account: &str) {
		let mut revisions = self.action_revisions.borrow_mut();
		if let Some(revision) = revisions.get_mut(account) {
			*revision = revision.wrapping_add(1);
		} else {
			revisions.insert(account.to_owned(), 1);
		}
	}

	pub fn message_uid(&self, account: &str, folder: &str, id: &str) -> Option<u32> {
		self.conn
			.query_row(
				"SELECT uid FROM messages WHERE account = ?1 AND folder = ?2 AND message_id = ?3 AND uid IS NOT NULL",
				params![account, folder, id],
				|row| row.get(0),
			)
			.optional()
			.expect("find current message UID")
	}

	/// Store a synced message, or update where an already stored one is now.
	pub fn insert(
		&self,
		account: &str,
		folder: &str,
		uid: Option<u32>,
		seen: bool,
		body_loaded: bool,
		p: &Parsed,
	) -> Inserted {
		let existing: Option<(i64, String)> = self
			.conn
			.query_row(
				"SELECT id, thread FROM messages WHERE account = ?1 AND message_id = ?2",
				params![account, p.message_id],
				|r| Ok((r.get(0)?, r.get(1)?)),
			)
			.optional()
			.expect("lookup message");
		if let Some((id, thread)) = existing {
			// Mail to yourself is in both folders: it stays in the Inbox, unread
			// there until read, until the Inbox says it left.
			self.conn
				.execute(
					"UPDATE messages SET folder = ?2,
                        uid = CASE WHEN folder = ?2 THEN COALESCE(?3, uid) ELSE ?3 END, seen = ?4,
                        stale_uid = CASE WHEN folder = ?2 AND ?3 IS NULL THEN stale_uid ELSE 0 END,
                        brand = COALESCE(brand, ?5)
                     WHERE id = ?1 AND NOT (folder = 'inbox' AND ?2 = 'sent')",
					params![id, folder, uid, seen, p.brand],
				)
				.expect("update message");
			if body_loaded {
				self.set_body(id, p);
			}
			return Inserted { id, thread, new: false };
		}
		let thread = self.thread_for(account, p);
		self.conn
			.execute(
				"INSERT INTO messages(account, folder, uid, message_id, thread, parents, subject,
                    nsubject, from_name, from_addr, reply_to, to_json, cc_json, date, preview,
                    text, html, attachments, body, bulk, seen, brand, delivered_to)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                    ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
				params![
					account,
					folder,
					uid,
					p.message_id,
					thread,
					json(&p.parents),
					p.subject,
					normalize_subject(&p.subject),
					p.from.name,
					p.from.addr,
					p.reply_to.as_ref().map(json),
					json(&p.to),
					json(&p.cc),
					p.date,
					p.preview,
					body_loaded.then_some(p.text.as_deref()).flatten(),
					body_loaded.then_some(p.html.as_deref()).flatten(),
					json(&p.attachments),
					body_loaded,
					p.bulk,
					seen,
					p.brand,
					json(&p.delivered_to),
				],
			)
			.expect("insert message");
		let id = self.conn.last_insert_rowid();
		self.index(id, p, body_loaded);
		// A reply in the meantime ends a snooze (TRI-5).
		if folder == INBOX {
			self.conn
				.execute(
					"UPDATE threads SET snooze_until = NULL WHERE account = ?1 AND thread = ?2",
					params![account, thread],
				)
				.expect("end snooze");
		}
		Inserted { id, thread, new: true }
	}

	fn index(&self, id: i64, p: &Parsed, with_body: bool) {
		let people: Vec<String> = std::iter::once(&p.from)
			.chain(p.to.iter())
			.chain(p.cc.iter())
			.map(|a| format!("{} {}", a.name, a.addr))
			.collect();
		let body = if with_body {
			p.text
				.clone()
				.or_else(|| p.html.as_deref().map(crate::mail_parse::html_to_text))
				.unwrap_or_default()
		} else {
			p.preview.clone()
		};
		self.conn
			.execute("DELETE FROM fts WHERE rowid = ?1", params![id])
			.expect("fts delete");
		self.conn
			.execute(
				"INSERT INTO fts(rowid, subject, people, body) VALUES(?1, ?2, ?3, ?4)",
				params![id, p.subject, people.join(" "), body],
			)
			.expect("fts insert");
	}

	/// Fill in the body of a message stored with headers only.
	pub fn set_body(&self, id: i64, p: &Parsed) {
		self.conn
			.execute(
				"UPDATE messages SET text = ?2, html = ?3, attachments = ?4, preview = ?5, body = 1
                 WHERE id = ?1",
				params![id, p.text, p.html, json(&p.attachments), p.preview],
			)
			.expect("set body");
		self.index(id, p, true);
	}

	/// Thread of a new message: a stored parent's, else a stored child's
	/// (replies can sync before what they answer), else a recent reply with
	/// the same subject and a shared participant, else its own id.
	fn thread_for(&self, account: &str, p: &Parsed) -> String {
		for parent in &p.parents {
			if let Some(thread) = self.thread_of(account, parent) {
				return thread;
			}
		}
		let child: Option<String> = self
			.conn
			.query_row(
				"SELECT thread FROM messages WHERE account = ?1 AND parents LIKE ?2 LIMIT 1",
				params![account, format!("%{}%", json(&p.message_id))],
				|r| r.get(0),
			)
			.optional()
			.expect("child thread");
		if let Some(thread) = child {
			return thread;
		}
		let nsubject = normalize_subject(&p.subject);
		let is_reply = !p.parents.is_empty() || nsubject != p.subject.trim().to_lowercase();
		if is_reply && !nsubject.is_empty() {
			let people: HashSet<&str> = std::iter::once(&p.from)
				.chain(&p.to)
				.chain(&p.cc)
				.map(|a| a.addr.as_str())
				.collect();
			let mut stmt = self
				.conn
				.prepare_cached(
					"SELECT thread, from_addr, to_json, cc_json FROM messages
                     WHERE account = ?1 AND nsubject = ?2 AND date BETWEEN ?3 AND ?4
                     ORDER BY date DESC",
				)
				.expect("subject thread");
			let rows = stmt
				.query_map(
					params![
						account,
						nsubject,
						p.date - SUBJECT_THREAD_WINDOW_SECS,
						p.date + SUBJECT_THREAD_WINDOW_SECS
					],
					|r| {
						Ok((
							r.get::<_, String>(0)?,
							r.get::<_, String>(1)?,
							r.get::<_, String>(2)?,
							r.get::<_, String>(3)?,
						))
					},
				)
				.expect("subject thread rows");
			for row in rows {
				let (thread, from, to, cc) = row.expect("subject row");
				let mut theirs: Vec<Addr> = serde_json::from_str(&to).unwrap_or_default();
				theirs.extend(serde_json::from_str::<Vec<Addr>>(&cc).unwrap_or_default());
				if people.contains(from.as_str()) || theirs.iter().any(|a| people.contains(a.addr.as_str())) {
					return thread;
				}
			}
		}
		p.message_id.clone()
	}

	pub fn has_thread(&self, account: &str, thread: &str) -> bool {
		self.conn
			.query_row(
				"SELECT EXISTS(SELECT 1 FROM messages WHERE account = ?1 AND thread = ?2)",
				params![account, thread],
				|r| r.get(0),
			)
			.expect("thread exists")
	}

	pub fn thread_of(&self, account: &str, message_id: &str) -> Option<String> {
		self.conn
			.query_row(
				"SELECT thread FROM messages WHERE account = ?1 AND message_id = ?2",
				params![account, message_id],
				|r| r.get(0),
			)
			.optional()
			.expect("thread of")
	}

	/// Messages of `folder` whose UIDs the server no longer lists there
	/// moved elsewhere — archived from another client, deleted.
	pub fn left_folder(&self, account: &str, folder: &str, gone: &[u32]) {
		let mut stmt = self
			.conn
			.prepare_cached(
				"UPDATE messages SET folder = 'archive', uid = NULL
                 WHERE account = ?1 AND folder = ?2 AND uid = ?3",
			)
			.expect("left folder");
		for uid in gone {
			stmt.execute(params![account, folder, uid]).expect("left folder row");
		}
	}

	pub fn set_seen_uids(&self, account: &str, folder: &str, seen: &[(u32, bool)]) -> bool {
		let mut stmt = self
			.conn
			.prepare_cached(
				"UPDATE messages SET seen = ?4 WHERE account = ?1 AND folder = ?2 AND uid = ?3 AND seen != ?4",
			)
			.expect("seen");
		let mut changed = false;
		for (uid, s) in seen {
			changed |= stmt.execute(params![account, folder, uid, s]).expect("seen row") != 0;
		}
		changed
	}

	// ── Views ───────────────────────────────────────────────────────────────

	/// The inbox of `accounts` at `now` (spec INB, GK).
	pub fn inbox(&self, accounts: &[AccountRef], now: i64) -> InboxView {
		self.inbox_of(
			accounts,
			now,
			"SELECT thread FROM messages WHERE account = ?1 AND folder = 'inbox'
             UNION SELECT thread FROM threads WHERE account = ?1 AND returned = 'reminder'",
		)
	}

	/// How many Important conversations of `account` have unread mail. Counted
	/// on every change, so it reads only the conversations that have any.
	pub fn unread_important(&self, account: &AccountRef, now: i64) -> usize {
		self.inbox_of(
			std::slice::from_ref(account),
			now,
			"SELECT DISTINCT thread FROM messages WHERE account = ?1 AND folder = 'inbox' AND seen = 0",
		)
		.unread_important
	}

	fn inbox_of(&self, accounts: &[AccountRef], now: i64, threads: &str) -> InboxView {
		let mut view = InboxView::default();
		let mut other: HashMap<String, SenderGroup> = HashMap::new();
		for account in accounts {
			let mut stmt = self.conn.prepare_cached(threads).expect("inbox threads");
			let threads: Vec<String> = stmt
				.query_map(params![account.key], |r| r.get(0))
				.expect("inbox threads")
				.map(|r| r.expect("thread"))
				.collect();
			for thread in threads {
				let Some(row) = self.thread_row(account, &thread, true) else {
					continue;
				};
				if row.muted {
					continue;
				}
				let state = self.thread_state(&account.key, &thread);
				if let Some(until) = state.snooze_until.filter(|u| *u > now) {
					view.next_snooze = Some(view.next_snooze.map_or(until, |n| n.min(until)));
					continue;
				}
				match self.gate(&account.key, &row.from_addr).as_deref() {
					Some("blocked" | "spam") => continue,
					None if account.gatekeeper && !account.owns(&row.from_addr) => {
						view.new_senders.push(row);
						continue;
					}
					_ => {}
				}
				if row.pinned || row.class == "important" {
					if row.unread {
						view.unread_important += 1;
					}
					view.important.push(row);
				} else {
					let group = other.entry(row.from_addr.clone()).or_insert_with(|| SenderGroup {
						name: row.from_name.clone(),
						addr: row.from_addr.clone(),
						unread: 0,
						threads: Vec::new(),
					});
					group.unread += usize::from(row.unread);
					group.threads.push(row);
				}
			}
		}
		view.important
			.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.key.cmp(&a.key)));
		view.new_senders.sort_by_key(|t| std::cmp::Reverse(t.key));
		let mut groups: Vec<SenderGroup> = other.into_values().collect();
		for g in &mut groups {
			g.threads.sort_by_key(|t| std::cmp::Reverse(t.key));
		}
		groups.sort_by(|a, b| b.threads[0].key.cmp(&a.threads[0].key));
		view.other = groups;
		view
	}

	/// One thread as an inbox row. `inbox_only` counts unread among inbox
	/// messages only.
	pub fn thread_row(&self, account: &AccountRef, thread: &str, inbox_only: bool) -> Option<ThreadRow> {
		let mut stmt = self
			.conn
			.prepare_cached(
				"SELECT subject, from_name, from_addr, date, preview, attachments, bulk, seen, folder, brand
                 FROM messages WHERE account = ?1 AND thread = ?2 ORDER BY date ASC",
			)
			.expect("thread row");
		let rows: Vec<RowMessage> = stmt
			.query_map(params![account.key, thread], |r| {
				Ok(RowMessage {
					subject: r.get(0)?,
					from_name: r.get(1)?,
					from_addr: r.get(2)?,
					date: r.get(3)?,
					preview: r.get(4)?,
					attachments: r.get(5)?,
					bulk: r.get(6)?,
					seen: r.get(7)?,
					folder: r.get(8)?,
					brand: r.get(9)?,
				})
			})
			.expect("thread rows")
			.map(|r| r.expect("thread message"))
			.collect();
		let latest = rows.last()?;
		let theirs = rows
			.iter()
			.rev()
			.find(|m| !account.owns(&m.from_addr))
			.unwrap_or(latest);
		let state = self.thread_state(&account.key, thread);
		let class = match self.sender_class(&account.key, &theirs.from_addr).as_deref() {
			Some("important") => "important",
			Some("other") => "other",
			_ if theirs.bulk => "other",
			_ => "important",
		};
		let unread = rows.iter().any(|m| !m.seen && (!inbox_only || m.folder == INBOX));
		let date = latest.date;
		Some(ThreadRow {
			account: account.key.clone(),
			thread: thread.to_string(),
			subject: rows[0].subject.clone(),
			from_name: if theirs.from_name.is_empty() {
				theirs.from_addr.clone()
			} else {
				theirs.from_name.clone()
			},
			from_addr: theirs.from_addr.clone(),
			count: rows.len(),
			unread,
			date,
			preview: latest.preview.clone(),
			mine: account.owns(&latest.from_addr),
			attachment: rows.iter().any(|m| m.attachments != "[]"),
			pinned: state.pinned,
			muted: state.muted,
			class,
			key: state.returned_at.map_or(date, |r| r.max(date)),
			returned: state.returned,
			remind_at: state.remind_at,
			summary: state.summary,
			brand: theirs.brand.clone(),
		})
	}

	pub fn thread(&self, account: &str, thread: &str) -> Vec<MessageView> {
		let mut stmt = self
			.conn
			.prepare_cached(
				"SELECT id, message_id, folder, uid, from_name, from_addr, reply_to, to_json,
                    cc_json, subject, date, text, html, attachments, body, seen, parents, brand, delivered_to
                 FROM messages WHERE account = ?1 AND thread = ?2 ORDER BY date ASC, id ASC",
			)
			.expect("thread");
		stmt.query_map(params![account, thread], |r| {
			Ok(MessageView {
				id: r.get(0)?,
				message_id: r.get(1)?,
				folder: r.get(2)?,
				uid: r.get(3)?,
				from: Addr {
					name: r.get(4)?,
					addr: r.get(5)?,
				},
				reply_to: r
					.get::<_, Option<String>>(6)?
					.and_then(|s| serde_json::from_str(&s).ok()),
				to: from_json(&r.get::<_, String>(7)?),
				cc: from_json(&r.get::<_, String>(8)?),
				subject: r.get(9)?,
				date: r.get(10)?,
				text: r.get(11)?,
				html: r.get(12)?,
				attachments: from_json(&r.get::<_, String>(13)?),
				body_loaded: r.get(14)?,
				seen: r.get(15)?,
				parents: from_json(&r.get::<_, String>(16)?),
				brand: r.get(17)?,
				delivered_to: from_json(&r.get::<_, String>(18)?),
			})
		})
		.expect("thread messages")
		.map(|r| r.expect("message"))
		.collect()
	}

	/// Full-text and field search over every stored message of `accounts`,
	/// one row per thread, newest first (spec SRCH-1, SRCH-2).
	pub fn search(&self, accounts: &[AccountRef], query: &str, limit: usize) -> Vec<ThreadRow> {
		let q = SearchQuery::parse(query);
		let mut sql = String::from("SELECT m.account, m.thread, MAX(m.date) AS d FROM messages m WHERE m.account IN (");
		sql.push_str(&vec!["?"; accounts.len()].join(","));
		sql.push(')');
		let mut args: Vec<rusqlite::types::Value> = accounts.iter().map(|a| a.key.clone().into()).collect();
		if !q.words.is_empty() {
			sql.push_str(" AND m.id IN (SELECT rowid FROM fts WHERE fts MATCH ?)");
			args.push(q.fts().into());
		}
		if let Some(from) = &q.from {
			sql.push_str(" AND (m.from_addr LIKE ? OR m.from_name LIKE ?)");
			args.push(format!("%{from}%").into());
			args.push(format!("%{from}%").into());
		}
		if let Some(to) = &q.to {
			sql.push_str(" AND (m.to_json LIKE ? OR m.cc_json LIKE ?)");
			args.push(format!("%{to}%").into());
			args.push(format!("%{to}%").into());
		}
		if q.attachment {
			sql.push_str(" AND m.attachments != '[]'");
		}
		sql.push_str(" AND m.folder != 'junk'");
		if q.unread {
			sql.push_str(" AND m.seen = 0");
		}
		if let Some(before) = q.before {
			sql.push_str(" AND m.date < ?");
			args.push(before.into());
		}
		if let Some(after) = q.after {
			sql.push_str(" AND m.date >= ?");
			args.push(after.into());
		}
		sql.push_str(" GROUP BY m.account, m.thread ORDER BY d DESC LIMIT ?");
		args.push((limit as i64).into());
		let Ok(mut stmt) = self.conn.prepare(&sql) else {
			return Vec::new();
		};
		let hits: Vec<(String, String)> =
			match stmt.query_map(rusqlite::params_from_iter(args), |r| Ok((r.get(0)?, r.get(1)?))) {
				Ok(rows) => rows.filter_map(Result::ok).collect(),
				// A malformed FTS query is the user's typo, not an error.
				Err(_) => return Vec::new(),
			};
		hits.into_iter()
			.filter_map(|(account, thread)| {
				let account = accounts.iter().find(|a| a.key == account)?;
				self.thread_row(account, &thread, false)
			})
			.collect()
	}

	/// Bodies of the latest messages the account sent to `addr`, newest
	/// first: the user's own voice, for AI drafts (AI-3).
	pub fn sent_to(&self, account: &str, addr: &str, limit: usize) -> Vec<String> {
		let mut stmt = self
			.conn
			.prepare_cached(
				"SELECT text FROM messages
                 WHERE account = ?1 AND folder = 'sent' AND text IS NOT NULL AND to_json LIKE ?2
                 ORDER BY date DESC LIMIT ?3",
			)
			.expect("sent to");
		stmt.query_map(params![account, format!("%\"{addr}\"%"), limit as i64], |r| r.get(0))
			.expect("sent to")
			.map(|r| r.expect("sent text"))
			.collect()
	}

	/// Messages of a thread still in the inbox, for Done and Mute.
	pub fn inbox_refs(&self, account: &str, thread: &str) -> Vec<ServerRef> {
		self.refs_where(account, thread, "folder = 'inbox'")
	}

	pub fn refs(&self, account: &str, thread: &str) -> Vec<ServerRef> {
		self.refs_where(account, thread, "1")
	}

	fn refs_where(&self, account: &str, thread: &str, filter: &str) -> Vec<ServerRef> {
		let mut stmt = self
			.conn
			.prepare(&format!(
				"SELECT uid, folder, message_id FROM messages
                 WHERE account = ?1 AND thread = ?2 AND {filter}"
			))
			.expect("refs");
		stmt.query_map(params![account, thread], |r| {
			Ok(ServerRef {
				uid: r.get(0)?,
				uid_validity: self.uidvalidity(account, &r.get::<_, String>(1)?),
				folder: r.get(1)?,
				message_id: r.get(2)?,
			})
		})
		.expect("refs")
		.map(|r| r.expect("ref"))
		.collect()
	}

	/// Where the store believes messages are now, ahead of the server move.
	pub fn move_local(&self, account: &str, message_ids: &[String], folder: &str) {
		let mut stmt = self
			.conn
			.prepare_cached(
				"UPDATE messages SET folder = ?3, uid = CASE WHEN ?3 = folder THEN uid ELSE NULL END,
                     stale_uid = CASE WHEN ?3 = folder THEN stale_uid ELSE 0 END
                 WHERE account = ?1 AND message_id = ?2",
			)
			.expect("move local");
		for id in message_ids {
			stmt.execute(params![account, id, folder]).expect("move local row");
		}
	}

	pub fn set_seen(&self, account: &str, message_ids: &[String], seen: bool) {
		let mut stmt = self
			.conn
			.prepare_cached("UPDATE messages SET seen = ?3 WHERE account = ?1 AND message_id = ?2")
			.expect("set seen");
		for id in message_ids {
			stmt.execute(params![account, id, seen]).expect("set seen row");
		}
	}

	pub fn message_by_id(&self, id: i64) -> Option<(String, String, Option<u32>, String)> {
		self.conn
			.query_row(
				"SELECT account, folder, uid, message_id FROM messages WHERE id = ?1",
				params![id],
				|r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
			)
			.optional()
			.expect("message by id")
	}

	// ── Thread state ────────────────────────────────────────────────────────

	pub fn thread_state(&self, account: &str, thread: &str) -> ThreadState {
		self.conn
			.query_row(
				"SELECT pinned, muted, snooze_until, returned, returned_at, remind_at, summary
                 FROM threads WHERE account = ?1 AND thread = ?2",
				params![account, thread],
				|r| {
					Ok(ThreadState {
						pinned: r.get(0)?,
						muted: r.get(1)?,
						snooze_until: r.get(2)?,
						returned: r.get(3)?,
						returned_at: r.get(4)?,
						remind_at: r.get(5)?,
						summary: r.get(6)?,
					})
				},
			)
			.optional()
			.expect("thread state")
			.unwrap_or_default()
	}

	fn update_thread(&self, account: &str, thread: &str, set: &str, value: rusqlite::types::Value) {
		self.conn
			.execute(
				"INSERT OR IGNORE INTO threads(account, thread) VALUES(?1, ?2)",
				params![account, thread],
			)
			.expect("thread row");
		self.conn
			.execute(
				&format!("UPDATE threads SET {set} = ?3 WHERE account = ?1 AND thread = ?2"),
				params![account, thread, value],
			)
			.expect("update thread");
	}

	pub fn set_pinned(&self, account: &str, thread: &str, on: bool) {
		self.update_thread(account, thread, "pinned", i64::from(on).into());
	}

	pub fn set_muted(&self, account: &str, thread: &str, on: bool) {
		self.update_thread(account, thread, "muted", i64::from(on).into());
	}

	pub fn set_summary(&self, account: &str, thread: &str, summary: &str) {
		self.update_thread(account, thread, "summary", summary.to_string().into());
	}

	/// Snooze until `until`, or wake now with `None`. Either way the thread
	/// is no longer marked as having come back.
	pub fn set_snooze(&self, account: &str, thread: &str, until: Option<i64>) {
		self.update_thread(account, thread, "snooze_until", until.into());
		self.update_thread(account, thread, "returned", rusqlite::types::Value::Null);
	}

	/// Snoozes due at `now` come back marked as returned (TRI-5).
	pub fn wake_snoozes(&self, now: i64) -> Vec<(String, String)> {
		let due = self.due("snooze_until", now);
		for (account, thread) in &due {
			self.conn
				.execute(
					"UPDATE threads SET returned = 'snooze', returned_at = snooze_until,
                        snooze_until = NULL WHERE account = ?1 AND thread = ?2",
					params![account, thread],
				)
				.expect("wake snooze");
		}
		due
	}

	/// Return `thread` to the inbox at `at` unless someone else writes after
	/// `since` (WRT-6).
	pub fn set_reminder(&self, account: &str, thread: &str, at: i64, since: i64) {
		self.update_thread(account, thread, "remind_at", at.into());
		self.update_thread(account, thread, "remind_since", since.into());
	}

	pub fn clear_reminder(&self, account: &str, thread: &str) {
		self.update_thread(account, thread, "remind_at", rusqlite::types::Value::Null);
		self.update_thread(account, thread, "returned", rusqlite::types::Value::Null);
	}

	/// Reminders due at `now`: unanswered threads come back to the inbox;
	/// answered ones are dropped quietly.
	pub fn fire_reminders(&self, now: i64, own: &HashMap<String, Vec<String>>) -> Vec<(String, String)> {
		let mut fired = Vec::new();
		for (account, thread) in self.due("remind_at", now) {
			let since: i64 = self
				.conn
				.query_row(
					"SELECT COALESCE(remind_since, 0) FROM threads WHERE account = ?1 AND thread = ?2",
					params![account, thread],
					|r| r.get(0),
				)
				.expect("remind since");
			let mine = own.get(&account).map(Vec::as_slice).unwrap_or_default();
			let answered = self
				.conn
				.prepare_cached("SELECT from_addr FROM messages WHERE account = ?1 AND thread = ?2 AND date > ?3")
				.expect("answered")
				.query_map(params![account, thread, since], |r| r.get::<_, String>(0))
				.expect("answered")
				.any(|from| !mine.contains(&from.expect("from address")));
			self.conn
				.execute(
					"UPDATE threads SET remind_at = NULL,
                        returned = CASE WHEN ?3 THEN returned ELSE 'reminder' END,
                        returned_at = CASE WHEN ?3 THEN returned_at ELSE ?4 END
                     WHERE account = ?1 AND thread = ?2",
					params![account, thread, answered, now],
				)
				.expect("fire reminder");
			if !answered {
				fired.push((account, thread));
			}
		}
		fired
	}

	fn due(&self, column: &str, now: i64) -> Vec<(String, String)> {
		let mut stmt = self
			.conn
			.prepare(&format!(
				"SELECT account, thread FROM threads WHERE {column} IS NOT NULL AND {column} <= ?1"
			))
			.expect("due");
		stmt.query_map(params![now], |r| Ok((r.get(0)?, r.get(1)?)))
			.expect("due")
			.map(|r| r.expect("due row"))
			.collect()
	}

	/// The next time after `now` a snooze, reminder or queued message falls due,
	/// to sleep until then. What was due and is still there waits for something
	/// else, such as the password of its account.
	pub fn next_due(&self, now: i64) -> Option<i64> {
		self.conn
			.query_row(
				"SELECT MIN(t) FROM (SELECT snooze_until AS t FROM threads WHERE snooze_until IS NOT NULL
                   UNION ALL SELECT remind_at FROM threads WHERE remind_at IS NOT NULL
                   UNION ALL SELECT send_at FROM outbox) WHERE t > ?1",
				[now],
				|r| r.get(0),
			)
			.expect("next due")
	}

	/// Which messages Done moved, so undo can bring the same ones back.
	pub fn set_done(&self, account: &str, thread: &str, ids: &[String]) {
		self.update_thread(account, thread, "done", json(&ids).into());
		self.update_thread(account, thread, "returned", rusqlite::types::Value::Null);
	}

	pub fn done_ids(&self, account: &str, thread: &str) -> Vec<String> {
		self.conn
			.query_row(
				"SELECT done FROM threads WHERE account = ?1 AND thread = ?2",
				params![account, thread],
				|r| r.get::<_, Option<String>>(0),
			)
			.optional()
			.expect("done ids")
			.flatten()
			.map(|s| from_json(&s))
			.unwrap_or_default()
	}

	// ── Senders ─────────────────────────────────────────────────────────────

	fn sender(&self, account: &str, addr: &str, column: &str) -> Option<String> {
		self.conn
			.query_row(
				&format!("SELECT {column} FROM senders WHERE account = ?1 AND addr = ?2"),
				params![account, addr],
				|r| r.get::<_, Option<String>>(0),
			)
			.optional()
			.expect("sender")
			.flatten()
	}

	fn set_sender(&self, account: &str, addr: &str, column: &str, value: Option<&str>) {
		self.conn
			.execute(
				"INSERT OR IGNORE INTO senders(account, addr) VALUES(?1, ?2)",
				params![account, addr],
			)
			.expect("sender row");
		self.conn
			.execute(
				&format!("UPDATE senders SET {column} = ?3 WHERE account = ?1 AND addr = ?2"),
				params![account, addr, value],
			)
			.expect("set sender");
	}

	/// `important` or `other` when the user moved the sender (INB-4).
	pub fn sender_class(&self, account: &str, addr: &str) -> Option<String> {
		self.sender(account, addr, "class")
	}

	pub fn set_sender_class(&self, account: &str, addr: &str, class: Option<&str>) {
		self.set_sender(account, addr, "class", class);
	}

	/// `accepted`, `blocked` or `spam` (GK-2, TRI-7).
	pub fn gate(&self, account: &str, addr: &str) -> Option<String> {
		self.sender(account, addr, "gate").filter(|gate| gate != GATE_SCREENED)
	}

	pub fn set_gate(&self, account: &str, addr: &str, gate: Option<&str>) {
		self.set_sender(account, addr, "gate", Some(gate.unwrap_or(GATE_SCREENED)));
	}

	/// `images` is an INTEGER column: read as text it fails on every sender
	/// with a row, so it has its own query.
	pub fn images_allowed(&self, account: &str, addr: &str) -> bool {
		self.conn
			.query_row(
				"SELECT images FROM senders WHERE account = ?1 AND addr = ?2",
				params![account, addr],
				|r| r.get::<_, i64>(0),
			)
			.optional()
			.expect("sender images")
			.is_some_and(|v| v == 1)
	}

	pub fn allow_images(&self, account: &str, addr: &str) {
		self.set_sender(account, addr, "images", Some("1"));
	}

	/// Everyone the account has heard from or written to so far is known:
	/// Gatekeeper only screens senders new after it is turned on (GK-1).
	pub fn accept_known_senders(&self, account: &str) {
		let mut addrs: HashSet<String> = HashSet::new();
		let mut stmt = self
			.conn
			.prepare("SELECT from_addr, to_json, cc_json, folder FROM messages WHERE account = ?1")
			.expect("known senders");
		let rows = stmt
			.query_map(params![account], |r| {
				Ok((
					r.get::<_, String>(0)?,
					r.get::<_, String>(1)?,
					r.get::<_, String>(2)?,
					r.get::<_, String>(3)?,
				))
			})
			.expect("known senders");
		for row in rows {
			let (from, to, cc, folder) = row.expect("known sender");
			addrs.insert(from);
			if folder == SENT {
				addrs.extend(from_json::<Addr>(&to).into_iter().map(|a| a.addr));
				addrs.extend(from_json::<Addr>(&cc).into_iter().map(|a| a.addr));
			}
		}
		for addr in addrs {
			self.accept_known_sender(account, &addr);
		}
	}

	/// Record a known correspondent without changing an explicit Gatekeeper decision.
	pub fn accept_known_sender(&self, account: &str, addr: &str) -> bool {
		self.conn
			.execute(
				"INSERT INTO senders(account, addr, gate) VALUES(?1, ?2, 'accepted')
				 ON CONFLICT(account, addr) DO UPDATE SET gate = excluded.gate WHERE senders.gate IS NULL",
				params![account, addr],
			)
			.expect("accept known sender")
			!= 0
	}

	// ── Outbox, drafts, queued actions, meta ────────────────────────────────

	#[allow(clippy::too_many_arguments)]
	pub fn queue_send(
		&self,
		account: &str,
		raw: &[u8],
		send_at: i64,
		remind_after: Option<i64>,
		thread: Option<&str>,
		message_id: &str,
		recipients: &[String],
		draft: Option<&str>,
	) -> i64 {
		self.conn
			.execute(
				"INSERT INTO outbox(account, raw, send_at, remind_after, thread, message_id, recipients, draft)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
				params![
					account,
					raw,
					send_at,
					remind_after,
					thread,
					message_id,
					json(&recipients),
					draft
				],
			)
			.expect("queue send");
		self.conn.last_insert_rowid()
	}

	/// Take a message back before it leaves; false once it is gone.
	pub fn cancel_send(&self, id: i64) -> bool {
		self.conn
			.execute("DELETE FROM outbox WHERE id = ?1", params![id])
			.expect("cancel send")
			> 0
	}

	pub fn is_queued(&self, id: i64) -> bool {
		self.conn
			.query_row("SELECT EXISTS(SELECT 1 FROM outbox WHERE id = ?1)", params![id], |r| {
				r.get(0)
			})
			.expect("look up queued send")
	}

	/// The draft a queued message was built from: what it comes back as when
	/// it is taken back. None for one queued before drafts were kept.
	pub fn send_draft(&self, id: i64) -> Option<String> {
		self.conn
			.query_row("SELECT draft FROM outbox WHERE id = ?1", params![id], |r| r.get(0))
			.optional()
			.expect("send draft")
			.flatten()
	}

	pub fn due_sends(&self, now: i64) -> Vec<Outgoing> {
		let mut stmt = self
			.conn
			.prepare(
				"SELECT id, account, raw, send_at, remind_after, message_id, recipients
                 FROM outbox WHERE send_at <= ?1 ORDER BY send_at",
			)
			.expect("due sends");
		stmt.query_map(params![now], |r| {
			Ok(Outgoing {
				id: r.get(0)?,
				account: r.get(1)?,
				raw: r.get(2)?,
				send_at: r.get(3)?,
				remind_after: r.get(4)?,
				message_id: r.get(5)?,
				recipients: from_json(&r.get::<_, String>(6)?),
			})
		})
		.expect("due sends")
		.map(|r| r.expect("outgoing"))
		.collect()
	}

	pub fn scheduled(&self) -> Vec<(i64, String, i64, Option<String>)> {
		let mut stmt = self
			.conn
			.prepare("SELECT id, account, send_at, thread FROM outbox ORDER BY send_at")
			.expect("scheduled");
		stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
			.expect("scheduled")
			.map(|r| r.expect("scheduled row"))
			.collect()
	}

	pub fn sent(&self, id: i64) {
		self.cancel_send(id);
	}

	/// A send that failed stays the same queued message, tried again at
	/// `retry_at`: Cancel still finds it, and its draft.
	pub fn send_failed(&self, id: i64, error: &str, retry_at: i64) {
		self.conn
			.execute(
				"UPDATE outbox SET error = ?2, send_at = ?3 WHERE id = ?1",
				params![id, error, retry_at],
			)
			.expect("send failed");
	}

	pub fn save_draft(&self, key: &str, json_text: &str, now: i64) {
		self.conn
			.execute(
				"INSERT INTO drafts(key, json, updated) VALUES(?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET json = excluded.json, updated = excluded.updated",
				params![key, json_text, now],
			)
			.expect("save draft");
	}

	pub fn delete_draft(&self, key: &str) {
		self.conn
			.execute("DELETE FROM drafts WHERE key = ?1", params![key])
			.expect("delete draft");
	}

	pub fn draft(&self, key: &str) -> Option<String> {
		self.conn
			.query_row("SELECT json FROM drafts WHERE key = ?1", params![key], |r| r.get(0))
			.optional()
			.expect("draft")
	}

	pub fn drafts(&self) -> Vec<(String, String)> {
		let mut stmt = self
			.conn
			.prepare("SELECT key, json FROM drafts ORDER BY updated DESC")
			.expect("drafts");
		stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
			.expect("drafts")
			.map(|r| r.expect("draft row"))
			.collect()
	}

	pub fn queue_action(&self, account: &str, kind: &str, refs: &[ServerRef]) {
		if refs.is_empty() {
			return;
		}
		let mut refs = refs.to_vec();
		for r in &mut refs {
			if r.uid.is_some() && r.uid_validity.is_none() {
				r.uid_validity = self.bound_uid_validity(account, r);
			}
		}
		self.conn
			.execute(
				"INSERT INTO actions(account, kind, refs) VALUES(?1, ?2, ?3)",
				params![account, kind, json(&refs)],
			)
			.expect("queue action");
		if let Some((_, token)) = self.inbox_retries.borrow().get(account) {
			if let Some(observation) = token.upgrade() {
				observation
					.affected_ids
					.lock()
					.unwrap()
					.extend(refs.into_iter().map(|r| r.message_id));
			}
		}
		self.bump_action_revision(account);
	}

	pub fn actions(&self, account: &str) -> Vec<QueuedAction> {
		let mut stmt = self
			.conn
			.prepare_cached("SELECT id, kind, refs, copy_progress FROM actions WHERE account = ?1 ORDER BY id")
			.expect("actions");
		stmt.query_map(params![account], |r| {
			Ok(QueuedAction {
				id: r.get(0)?,
				kind: r.get(1)?,
				refs: from_json(&r.get::<_, String>(2)?),
				copy: r
					.get::<_, Option<String>>(3)?
					.map(|progress| serde_json::from_str(&progress).expect("saved IMAP COPY progress")),
			})
		})
		.expect("actions")
		.map(|r| r.expect("action"))
		.collect()
	}

	pub fn action_done(&self, account: &str, id: i64) {
		if self
			.conn
			.execute(
				"DELETE FROM actions WHERE id = ?1 AND account = ?2",
				params![id, account],
			)
			.expect("action done")
			!= 0
		{
			self.bump_action_revision(account);
		}
	}

	pub fn record_copy(&self, id: i64, progress: &CopyProgress) {
		self.conn
			.execute(
				"UPDATE actions SET copy_progress = ?2 WHERE id = ?1",
				params![id, json(progress)],
			)
			.expect("record IMAP COPY progress");
	}

	pub fn reject_action(&self, account: &str, action: &QueuedAction) -> bool {
		let tx = self.conn.unchecked_transaction().expect("begin rejected action repair");
		let mut changed = false;
		if matches!(action.kind.as_str(), "archive" | "spam") {
			let validity = self.uidvalidity(account, INBOX);
			let lower = action
				.refs
				.iter()
				.map(|r| {
					let bound = r.uid_validity.or_else(|| self.bound_uid_validity(account, r));
					r.uid.filter(|_| validity.is_some() && bound == validity).unwrap_or(1)
				})
				.min()
				.unwrap_or(1);
			// The pending move hid these messages locally. Rescan their server
			// range even if delivery had already checkpointed past it.
			tx.execute(
				"UPDATE folders SET sync_next = MIN(COALESCE(sync_next, ?3), ?3),
                                    sync_mailbox = COALESCE(sync_mailbox, 'INBOX')
                 WHERE account = ?1 AND folder = ?2",
				params![account, INBOX, lower],
			)
			.expect("rewind Inbox after rejected move");
		} else if matches!(action.kind.as_str(), "restore" | "unspam") {
			let source = if action.kind == "restore" { ARCHIVE } else { JUNK };
			// A later move can leave the same UID-less Inbox row. Only undo the
			// location while this action still owns it, not a newer move.
			let later_moves: HashSet<_> = self
				.actions(account)
				.into_iter()
				.filter(|a| a.id > action.id && matches!(a.kind.as_str(), "archive" | "spam" | "restore" | "unspam"))
				.flat_map(|a| a.refs.into_iter().map(|r| r.message_id))
				.collect();
			let mut restore = tx
				.prepare_cached(
					"UPDATE messages SET folder = ?4
                     WHERE account = ?1 AND message_id = ?2 AND folder = ?3 AND uid IS NULL",
				)
				.expect("prepare rejected return repair");
			for r in &action.refs {
				if !later_moves.contains(&r.message_id) {
					changed |= restore
						.execute(params![account, r.message_id, INBOX, source])
						.expect("repair rejected return")
						!= 0;
				}
			}
		}
		if matches!(action.kind.as_str(), "seen" | "unseen") {
			tx.execute(
				"UPDATE actions SET kind = 'refresh_flags' WHERE id = ?1",
				params![action.id],
			)
			.expect("queue rejected flag refresh");
		} else {
			tx.execute("DELETE FROM actions WHERE id = ?1", params![action.id])
				.expect("drop rejected action");
		}
		tx.commit().expect("commit rejected action repair");
		self.bump_action_revision(account);
		changed
	}

	/// Older databases have only the online marker; do not restart their initial import.
	pub fn initial_inbox_pending(&self, account: &str) -> bool {
		self.meta(&format!("initial_inbox_import:{account}")).map_or_else(
			|| self.meta(&format!("synced:{account}")).is_none(),
			|state| state == "pending",
		)
	}

	pub fn finish_initial_inbox(&self, account: &str, validity: u32, covered_through: u32) {
		if self
			.initial_inbox_upper(account, validity)
			.is_some_and(|upper| upper <= covered_through)
			&& self.initial_inbox_pending(account)
			&& self.sync_identity_matches(account, INBOX, "INBOX", validity)
		{
			self.set_meta(&format!("initial_inbox_import:{account}"), "complete");
		}
	}

	/// The first observable Inbox snapshot, kept until the UID generation changes.
	pub fn initial_inbox_upper(&self, account: &str, validity: u32) -> Option<u32> {
		let value = self.meta(&format!("initial_inbox:{account}"))?;
		let (generation, upper) = value.split_once(':')?;
		if generation.parse::<u32>().ok()? != validity {
			return None;
		}
		upper.parse().ok()
	}

	/// Keep verified evidence even if triage moves the message before the first snapshot.
	pub fn remember_inbox_search_sender(&self, account: &str, validity: u32, uid: u32, addr: &str) {
		if self.initial_inbox_pending(account) && self.initial_inbox_upper(account, validity).is_none() {
			self.conn
				.execute(
					"INSERT OR IGNORE INTO inbox_search_senders VALUES(?1, ?2, ?3, ?4)",
					params![account, validity, uid, addr],
				)
				.expect("record Inbox search evidence");
		}
	}

	/// A verified UID moved out before delivery SEARCH still bounds prior history.
	pub fn inbox_search_upper(&self, account: &str, validity: u32) -> Option<u32> {
		self.conn
			.query_row(
				"SELECT MAX(uid) FROM inbox_search_senders WHERE account = ?1 AND uidvalidity = ?2",
				params![account, validity],
				|row| row.get(0),
			)
			.expect("read Inbox search bound")
	}

	/// Record the frozen cutoff and report whether Gatekeeper decisions changed.
	pub fn remember_initial_inbox(&self, account: &str, validity: u32, upper: u32, gatekeeper: bool) -> bool {
		if !self.sync_identity_matches(account, INBOX, "INBOX", validity)
			|| !self.initial_inbox_pending(account)
			|| self.initial_inbox_upper(account, validity).is_some()
		{
			return false;
		}
		let mut changed = false;
		if gatekeeper {
			// Search may already have cached these UIDs, so delivery won't publish them again.
			let mut stmt = self
				.conn
				.prepare(
					"SELECT from_addr FROM messages WHERE account = ?1 AND folder = ?2 AND uid <= ?3
					 UNION SELECT addr FROM inbox_search_senders WHERE account = ?1 AND uidvalidity = ?4 AND uid <= ?3",
				)
				.expect("cached historical senders");
			let rows = stmt
				.query_map(params![account, INBOX, upper, validity], |row| row.get::<_, String>(0))
				.expect("cached historical senders");
			for addr in rows {
				changed |= self.accept_known_sender(account, &addr.expect("historical sender"));
			}
		}
		// Unlike the UID bound, import progress survives a UIDVALIDITY reset.
		self.set_meta(&format!("initial_inbox_import:{account}"), "pending");
		self.set_meta(&format!("initial_inbox:{account}"), &format!("{validity}:{upper}"));
		self.conn
			.execute("DELETE FROM inbox_search_senders WHERE account = ?1", [account])
			.expect("clear Inbox search evidence after first snapshot");
		changed
	}

	pub fn meta(&self, key: &str) -> Option<String> {
		self.conn
			.query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| r.get(0))
			.optional()
			.expect("meta")
	}

	pub fn set_meta(&self, key: &str, value: &str) {
		self.conn
			.execute(
				"INSERT INTO meta(key, value) VALUES(?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
				params![key, value],
			)
			.expect("set meta");
	}

	/// Everything stored for an account (SYN-6).
	pub fn forget_account(&self, account: &str) {
		self.conn
			.execute(
				"DELETE FROM fts WHERE rowid IN (SELECT id FROM messages WHERE account = ?1)",
				params![account],
			)
			.expect("forget fts");
		for table in [
			"messages",
			"threads",
			"senders",
			"folders",
			"outbox",
			"actions",
			"inbox_search_senders",
		] {
			self.conn
				.execute(&format!("DELETE FROM {table} WHERE account = ?1"), params![account])
				.expect("forget account");
		}
		self.conn
			.execute("DELETE FROM meta WHERE key LIKE ?1", params![format!("%:{account}")])
			.expect("forget meta");
		self.invalidate_inbox_retry(account);
		// An in-flight read must not publish if this account is removed and re-added.
		self.bump_action_revision(account);
	}
}

fn json<T: Serialize + ?Sized>(value: &T) -> String {
	serde_json::to_string(value).expect("serialize")
}

fn from_json<T: serde::de::DeserializeOwned>(s: &str) -> Vec<T> {
	serde_json::from_str(s).unwrap_or_default()
}

/// Spec SRCH-2: `from:`, `to:`, `has:attachment`, `is:unread`, `before:`,
/// `after:` (YYYY-MM-DD) and free words.
#[derive(Debug, Default, PartialEq)]
pub struct SearchQuery {
	pub words: Vec<String>,
	pub from: Option<String>,
	pub to: Option<String>,
	pub attachment: bool,
	pub unread: bool,
	pub before: Option<i64>,
	pub after: Option<i64>,
}

impl SearchQuery {
	pub fn parse(query: &str) -> Self {
		let mut q = Self::default();
		for token in query.split_whitespace() {
			let lower = token.to_lowercase();
			if let Some(v) = lower.strip_prefix("from:") {
				q.from = Some(v.to_string());
			} else if let Some(v) = lower.strip_prefix("to:") {
				q.to = Some(v.to_string());
			} else if lower == "has:attachment" {
				q.attachment = true;
			} else if lower == "is:unread" {
				q.unread = true;
			} else if let Some(v) = lower.strip_prefix("before:") {
				q.before = day_start(v);
			} else if let Some(v) = lower.strip_prefix("after:") {
				q.after = day_start(v);
			} else {
				q.words.push(token.to_string());
			}
		}
		q
	}

	/// Words as FTS5 prefix terms, quoted so punctuation is never syntax.
	fn fts(&self) -> String {
		self.words
			.iter()
			.map(|w| format!("\"{}\"*", w.replace('"', "")))
			.collect::<Vec<_>>()
			.join(" ")
	}
}

/// Unix seconds at UTC midnight of `YYYY-MM-DD`.
fn day_start(date: &str) -> Option<i64> {
	let mut parts = date.split('-').map(|p| p.parse::<i64>());
	let (y, m, d) = (parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?);
	if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
		return None;
	}
	// Days from civil, Howard Hinnant's algorithm.
	let y = if m <= 2 { y - 1 } else { y };
	let era = if y >= 0 { y } else { y - 399 } / 400;
	let yoe = y - era * 400;
	let mp = (m + 9) % 12;
	let doy = (153 * mp + 2) / 5 + d - 1;
	let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
	Some((era * 146_097 + doe - 719_468) * 86_400)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn legacy_sent_uid_without_a_physical_mailbox_is_invalidated_even_at_same_validity() {
		let store = Store::in_memory();
		store
			.conn
			.execute(
				"INSERT INTO folders (account, folder, uidvalidity) VALUES ('a', 'sent', 7)",
				[],
			)
			.unwrap();
		let cached = Parsed {
			message_id: "old@example.test".into(),
			..Default::default()
		};
		store.insert("a", SENT, Some(20), true, true, &cached);
		let revision = store.action_revision("a");

		assert_eq!(store.sync_checkpoint("a", SENT, "Sent", 7), (None, true));
		assert_ne!(store.action_revision("a"), revision);
		assert_eq!(store.message_uid("a", SENT, &cached.message_id), None);
		assert_eq!(store.stale_message_ids("a", SENT), [cached.message_id]);
		assert_eq!(store.sync_checkpoint("a", SENT, "Sent", 7), (None, false));
	}

	#[test]
	fn mail_to_yourself_stays_in_the_inbox() {
		let s = Store::in_memory();
		let p = msg("self", &[], "me@x.org", "Note", 1, false);
		let folder = |s: &Store| {
			s.conn
				.query_row(
					"SELECT folder, uid, seen FROM messages WHERE message_id = 'self'",
					[],
					|r| {
						Ok((
							r.get::<_, String>(0)?,
							r.get::<_, Option<u32>>(1)?,
							r.get::<_, bool>(2)?,
						))
					},
				)
				.unwrap()
		};
		// Sent from here, it is in Sent first, then arrives, then the Sent copy syncs.
		s.insert("a", SENT, None, true, true, &p);
		assert_eq!(folder(&s), (SENT.into(), None, true));
		s.insert("a", INBOX, Some(7), false, true, &p);
		assert_eq!(folder(&s), (INBOX.into(), Some(7), false));
		s.insert("a", SENT, Some(40), true, true, &p);
		assert_eq!(folder(&s), (INBOX.into(), Some(7), false));
		// Any other folder still moves it.
		s.insert("a", "archive", Some(3), true, true, &p);
		assert_eq!(folder(&s), ("archive".into(), Some(3), true));
	}

	fn msg(id: &str, parents: &[&str], from: &str, subject: &str, date: i64, bulk: bool) -> Parsed {
		Parsed {
			message_id: id.into(),
			parents: parents.iter().map(|s| s.to_string()).collect(),
			from: Addr {
				name: from.split('@').next().unwrap().into(),
				addr: from.into(),
			},
			to: vec![Addr {
				name: String::new(),
				addr: "me@x.org".into(),
			}],
			subject: subject.into(),
			date,
			preview: format!("preview of {id}"),
			text: Some(format!("body of {id}")),
			bulk,
			..Default::default()
		}
	}

	fn acct(gatekeeper: bool) -> AccountRef {
		AccountRef {
			key: "a".into(),
			own: vec!["me@x.org".into(), "sales@x.org".into()],
			default_from: "me@x.org".into(),
			gatekeeper,
		}
	}

	#[test]
	fn replies_go_out_from_the_address_the_mail_was_sent_to() {
		let s = Store::in_memory();
		let mut a = acct(false);
		a.default_from = "sales@x.org".into();
		let sent_to = |id: &str, from: &str, to: &str, cc: &str, delivered: &[&str]| {
			let addr = |addr: &str| Addr {
				name: String::new(),
				addr: addr.into(),
			};
			let mut p = msg(id, &[], from, id, 1, false);
			p.to = vec![addr("list@y"), addr(to)];
			p.cc = vec![addr(cc)];
			p.delivered_to = delivered.iter().map(|d| d.to_string()).collect();
			let thread = s.insert("a", INBOX, None, false, true, &p).thread;
			a.reply_from(&s.thread("a", &thread)[0])
		};
		assert_eq!(sent_to("to", "ann@y", "me@x.org", "sales@x.org", &[]), "me@x.org");
		assert_eq!(
			sent_to("cc", "ann@y", "bob@y", "me@x.org", &["sales@x.org"]),
			"me@x.org"
		);
		let both = ["me@x.org", "sales@x.org"];
		assert_eq!(sent_to("bcc", "ann@y", "bob@y", "carl@y", &both), "sales@x.org");
		assert_eq!(sent_to("box", "ann@y", "bob@y", "carl@y", &["me@x.org"]), "me@x.org");
		assert_eq!(sent_to("none", "ann@y", "bob@y", "carl@y", &[]), "sales@x.org");
		assert_eq!(sent_to("mine", "me@x.org", "bob@y", "carl@y", &[]), "me@x.org");
	}

	#[test]
	fn mail_from_an_alias_is_the_users() {
		let s = Store::in_memory();
		let thread = s
			.insert(
				"a",
				INBOX,
				Some(1),
				true,
				true,
				&msg("q", &[], "ann@y", "Hi", 10, false),
			)
			.thread;
		s.insert(
			"a",
			SENT,
			Some(2),
			true,
			true,
			&msg("r", &["q"], "sales@x.org", "Re: Hi", 20, false),
		);
		let row = s.thread_row(&acct(true), &thread, false).unwrap();
		assert!(row.mine);
		assert_eq!(row.from_addr, "ann@y");
		let own = HashMap::from([("a".to_string(), acct(false).own)]);
		s.set_reminder("a", &thread, 30, 5);
		assert!(s.fire_reminders(30, &own).is_empty(), "ann wrote after it was set");
		s.set_reminder("a", &thread, 30, 15);
		assert_eq!(s.fire_reminders(30, &own).len(), 1, "only the alias wrote since");
	}

	#[test]
	fn replies_thread_by_reference_in_any_order() {
		let s = Store::in_memory();
		let child = s.insert(
			"a",
			INBOX,
			Some(2),
			false,
			true,
			&msg("c", &["p"], "bob@y", "Re: Plan", 20, false),
		);
		let parent = s.insert(
			"a",
			INBOX,
			Some(1),
			true,
			true,
			&msg("p", &[], "anna@y", "Plan", 10, false),
		);
		assert_eq!(child.thread, "c");
		assert_eq!(parent.thread, "c", "a parent synced late joins its reply's thread");
		let later = s.insert(
			"a",
			INBOX,
			Some(3),
			false,
			true,
			&msg("d", &["c"], "anna@y", "Re: Plan", 30, false),
		);
		assert_eq!(later.thread, "c");
		assert_eq!(s.thread("a", "c").len(), 3);
	}

	#[test]
	fn subject_fallback_needs_a_reply_and_a_shared_person() {
		let s = Store::in_memory();
		s.insert(
			"a",
			INBOX,
			Some(1),
			true,
			true,
			&msg("p", &[], "anna@y", "Invoice", 10, false),
		);
		let reply = s.insert(
			"a",
			INBOX,
			Some(2),
			true,
			true,
			&msg("r", &[], "anna@y", "Re: Invoice", 20, false),
		);
		assert_eq!(reply.thread, "p");
		let stranger = s.insert(
			"a",
			INBOX,
			Some(3),
			true,
			true,
			&msg("q", &[], "eve@z", "Invoice", 30, false),
		);
		assert_eq!(stranger.thread, "q");
	}

	#[test]
	fn inbox_splits_important_other_pins_and_snoozes() {
		let s = Store::in_memory();
		s.insert(
			"a",
			INBOX,
			Some(1),
			false,
			true,
			&msg("m1", &[], "anna@y", "Hi", 10, false),
		);
		s.insert(
			"a",
			INBOX,
			Some(2),
			false,
			true,
			&msg("m2", &[], "news@shop", "Sale", 20, true),
		);
		s.insert(
			"a",
			INBOX,
			Some(3),
			true,
			true,
			&msg("m3", &[], "bob@y", "Old", 5, false),
		);
		s.insert(
			"a",
			INBOX,
			Some(4),
			true,
			true,
			&msg("m4", &[], "carl@y", "Later", 15, false),
		);
		s.set_pinned("a", "m3", true);
		s.set_snooze("a", "m4", Some(1000));

		let v = s.inbox(&[acct(false)], 100);
		let important: Vec<&str> = v.important.iter().map(|t| t.thread.as_str()).collect();
		assert_eq!(important, vec!["m3", "m1"], "pinned first, then newest");
		assert_eq!(v.other.len(), 1);
		assert_eq!(v.other[0].addr, "news@shop");
		assert_eq!(v.next_snooze, Some(1000));
		assert_eq!(v.unread_important, 1);
		assert_eq!(s.unread_important(&acct(false), 100), 1);

		s.set_sender_class("a", "news@shop", Some("important"));
		assert!(s.inbox(&[acct(false)], 100).other.is_empty(), "INB-4 moves the sender");

		assert_eq!(s.wake_snoozes(1000), vec![("a".to_string(), "m4".to_string())]);
		let woke = s.inbox(&[acct(false)], 1001);
		let row = woke.important.iter().find(|t| t.thread == "m4").unwrap();
		assert_eq!(row.returned.as_deref(), Some("snooze"));
		assert_eq!(row.key, 1000);
	}

	#[test]
	fn done_and_moves_leave_the_inbox() {
		let s = Store::in_memory();
		s.insert(
			"a",
			INBOX,
			Some(1),
			false,
			true,
			&msg("m1", &[], "anna@y", "Hi", 10, false),
		);
		let refs = s.inbox_refs("a", "m1");
		assert_eq!(
			refs,
			vec![ServerRef {
				uid: Some(1),
				uid_validity: None,
				folder: INBOX.into(),
				message_id: "m1".into()
			}]
		);
		s.move_local("a", &["m1".to_string()], ARCHIVE);
		assert!(s.inbox(&[acct(false)], 100).important.is_empty());
		assert_eq!(s.search(&[acct(false)], "from:anna", 10)[0].thread, "m1");
		s.move_local("a", &["m1".to_string()], INBOX);
		assert_eq!(s.inbox(&[acct(false)], 100).important.len(), 1);
	}

	#[test]
	fn gatekeeper_upgrade_preserves_ambiguous_legacy_null_decisions_once() {
		let store = Store::in_memory();
		store
			.conn
			.execute("DELETE FROM meta WHERE key = 'gatekeeper_explicit_clear_v1'", [])
			.unwrap();
		store.set_meta("gk:a", "1");
		store.set_sender("a", "legacy@example.test", "gate", None);
		store.set_sender("b", "legacy@example.test", "gate", None);
		store.migrate().unwrap();

		store.accept_known_sender("a", "legacy@example.test");
		store.accept_known_sender("b", "legacy@example.test");
		assert_eq!(store.gate("a", "legacy@example.test"), None);
		assert_eq!(store.gate("b", "legacy@example.test").as_deref(), Some("accepted"));

		store.set_sender_class("a", "new@example.test", Some("other"));
		store.migrate().unwrap();
		store.accept_known_sender("a", "new@example.test");
		assert_eq!(store.gate("a", "new@example.test").as_deref(), Some("accepted"));
	}

	#[test]
	fn gatekeeper_holds_only_senders_new_since_it_was_turned_on() {
		let s = Store::in_memory();
		s.insert(
			"a",
			INBOX,
			Some(1),
			false,
			true,
			&msg("m1", &[], "anna@y", "Hi", 10, false),
		);
		s.accept_known_senders("a");
		s.insert(
			"a",
			INBOX,
			Some(2),
			false,
			true,
			&msg("m2", &[], "new@z", "Hello", 20, false),
		);
		let v = s.inbox(&[acct(true)], 100);
		assert_eq!(v.new_senders.len(), 1);
		assert_eq!(v.important.len(), 1);
		s.set_gate("a", "new@z", Some("blocked"));
		let v = s.inbox(&[acct(true)], 100);
		assert!(v.new_senders.is_empty());
		assert_eq!(v.important.len(), 1);
	}

	#[test]
	fn images_allowed_reads_senders_with_a_row() {
		let s = Store::in_memory();
		assert!(!s.images_allowed("a", "anna@y"));
		s.set_gate("a", "anna@y", Some("accepted"));
		assert!(!s.images_allowed("a", "anna@y"));
		s.allow_images("a", "anna@y");
		assert!(s.images_allowed("a", "anna@y"));
	}

	#[test]
	fn reminders_return_only_unanswered_threads() {
		let s = Store::in_memory();
		s.insert(
			"a",
			SENT,
			Some(1),
			true,
			true,
			&msg("s1", &[], "me@x.org", "Question", 10, false),
		);
		s.insert(
			"a",
			SENT,
			Some(2),
			true,
			true,
			&msg("s2", &[], "me@x.org", "Other", 10, false),
		);
		s.set_reminder("a", "s1", 100, 10);
		s.set_reminder("a", "s2", 100, 10);
		s.insert(
			"a",
			INBOX,
			Some(3),
			false,
			true,
			&msg("r2", &["s2"], "bob@y", "Re: Other", 50, false),
		);
		let own = HashMap::from([("a".to_string(), acct(false).own)]);
		assert_eq!(s.fire_reminders(100, &own), vec![("a".to_string(), "s1".to_string())]);
		let v = s.inbox(&[acct(false)], 101);
		let row = v.important.iter().find(|t| t.thread == "s1").unwrap();
		assert_eq!(row.returned.as_deref(), Some("reminder"));
	}

	#[test]
	fn spam_leaves_inbox_and_search() {
		let s = Store::in_memory();
		s.insert(
			"a",
			INBOX,
			Some(1),
			false,
			true,
			&msg("m1", &[], "spam@z", "Cheap pills", 10, false),
		);
		s.move_local("a", &["m1".to_string()], JUNK);
		assert!(s.inbox(&[acct(false)], 100).important.is_empty());
		assert!(s.search(&[acct(false)], "pills", 10).is_empty());
		s.move_local("a", &["m1".to_string()], INBOX);
		assert_eq!(s.search(&[acct(false)], "pills", 10).len(), 1);
		s.set_gate("a", "spam@z", Some("spam"));
		assert!(s.inbox(&[acct(false)], 100).important.is_empty());
	}

	#[test]
	fn search_understands_fields_and_words() {
		let s = Store::in_memory();
		s.insert(
			"a",
			INBOX,
			Some(1),
			false,
			true,
			&msg("m1", &[], "anna@y", "Budget review", 10, false),
		);
		s.insert(
			"a",
			ARCHIVE,
			Some(2),
			true,
			true,
			&msg("m2", &[], "bob@y", "Holiday", 20, false),
		);
		let hits = |q: &str| -> Vec<String> { s.search(&[acct(false)], q, 10).into_iter().map(|t| t.thread).collect() };
		assert_eq!(hits("budg"), vec!["m1"]);
		assert_eq!(hits("from:bob"), vec!["m2"]);
		assert_eq!(hits("is:unread"), vec!["m1"]);
		assert_eq!(hits("body"), vec!["m2", "m1"]);
		assert!(hits("\"unbalanced").is_empty());
		assert_eq!(SearchQuery::parse("after:2026-10-13").after, Some(1_791_849_600));
	}

	#[test]
	fn outbox_and_actions_round_trip() {
		let s = Store::in_memory();
		let id = s.queue_send(
			"a",
			b"raw",
			50,
			Some(3600),
			Some("t"),
			"mid",
			&["x@y".to_string()],
			Some("{}"),
		);
		assert!(s.due_sends(49).is_empty());
		assert_eq!(s.due_sends(50)[0].id, id);
		// A failed send waits as the same message, its draft with it.
		s.send_failed(id, "SMTP: down", 110);
		assert!(s.due_sends(109).is_empty());
		assert_eq!(s.due_sends(110)[0].id, id);
		assert_eq!(s.send_draft(id).as_deref(), Some("{}"));
		assert!(s.cancel_send(id));
		assert!(!s.cancel_send(id));
		assert!(s.send_draft(id).is_none());
		let r = ServerRef {
			uid: Some(1),
			uid_validity: None,
			folder: INBOX.into(),
			message_id: "m".into(),
		};
		s.queue_action("a", "archive", std::slice::from_ref(&r));
		assert_eq!(s.pending_ids("a"), HashSet::from(["m".to_string()]));
		let a = s.actions("a");
		s.action_done("a", a[0].id);
		assert!(s.actions("a").is_empty());
	}
}
