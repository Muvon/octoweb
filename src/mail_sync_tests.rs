use super::*;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::time::Instant;

const TEST_TIMEOUT: Duration = Duration::from_secs(2);

fn account() -> Account {
	Account {
		key: "a".into(),
		provider: MailProvider::Other,
		address: "me@example.test".into(),
		identities: Vec::new(),
		default_from: String::new(),
		gatekeeper: false,
		imap_host: "localhost".into(),
		imap_port: 0,
		imap_tls: false,
		imap_logins: vec!["me".into()],
		smtp_host: "localhost".into(),
		smtp_port: 0,
		smtp_security: SmtpSecurity::Plain,
		smtp_login: String::new(),
		archive_folder: String::new(),
		password: String::new(),
		oauth: None,
	}
}

fn state(account: &Account) -> (Shared, Arc<Mutex<Vec<Event>>>) {
	let events = Arc::new(Mutex::new(Vec::new()));
	let sink = events.clone();
	let shared = Shared {
		store: Mutex::new(Store::in_memory()),
		accounts: Mutex::new(HashMap::from([(account.key.clone(), account.clone())])),
		folders: Mutex::new(HashMap::new()),
		wake: Mutex::new(HashMap::new()),
		clock: Notify::new(),
		sending: Mutex::new(None),
		sink: Box::new(move |event| sink.lock().unwrap().push(event)),
	};
	(shared, events)
}

/// Each step verifies a command and replies using its actual IMAP request tag.
/// An untagged reply to DONE can use the preceding IDLE tag.
async fn script(steps: Vec<(String, String)>) -> (Session, tokio::task::JoinHandle<()>) {
	let (client, server) = tokio::io::duplex(16_384);
	let server = tokio::spawn(async move {
		let mut io = BufReader::new(server);
		let mut tag = String::new();
		for (command, reply) in steps {
			let mut line = String::new();
			assert_ne!(io.read_line(&mut line).await.unwrap(), 0, "waiting for {command}");
			if command == "DONE" {
				assert_eq!(line.trim_end(), command);
			} else {
				let (actual_tag, actual_command) = line.trim_end().split_once(' ').unwrap();
				assert_eq!(actual_command, command);
				tag = actual_tag.to_string();
			}
			io.write_all(reply.replace("@tag@", &tag).as_bytes()).await.unwrap();
		}
	});
	let client = async_imap::Client::new(Box::new(client) as Box<dyn Io>);
	let session = client.login("me", "pw").await.unwrap();
	(session, server)
}

fn step(command: &str, reply: &str) -> (String, String) {
	(command.into(), reply.into())
}

fn login() -> (String, String) {
	step("LOGIN \"me\" \"pw\"", "@tag@ OK login\r\n")
}

fn body(uid: u32, header_only: bool) -> String {
	body_from(uid, header_only, "alice@example.test")
}

fn body_from(uid: u32, header_only: bool, from: &str) -> String {
	let raw = format!("From: Alice <{from}>\r\nTo: me@example.test\r\nSubject: Message {uid}\r\nMessage-ID: <m{uid}@example.test>\r\n\r\nhello\r\n");
	let section = if header_only { "HEADER" } else { "" };
	format!(
		"* 1 FETCH (UID {uid} FLAGS () BODY[{section}] {{{}}}\r\n{raw})\r\n@tag@ OK fetched\r\n",
		raw.len()
	)
}

#[test]
fn checkpoint_is_generation_scoped_and_never_regresses() {
	let store = Store::in_memory();
	assert_eq!(store.sync_checkpoint("a", INBOX, INBOX_NAME, 7), (None, false));
	store.remember_initial_inbox("a", 7, 20, false);
	store.advance_sync_checkpoint("a", INBOX, 7, 20);
	store.advance_sync_checkpoint("a", INBOX, 7, 18);
	assert_eq!(store.sync_checkpoint("a", INBOX, INBOX_NAME, 7), (Some(20), false));
	store.remember_initial_inbox("a", 7, 21, false);
	assert_eq!(store.initial_inbox_upper("a", 7), Some(20));
	assert_eq!(store.sync_checkpoint("a", INBOX, INBOX_NAME, 8), (None, true));
	assert_eq!(store.initial_inbox_upper("a", 7), None);
	assert_eq!(store.initial_inbox_upper("a", 8), None);
	store.advance_sync_checkpoint("a", INBOX, 7, 35);
	assert_eq!(store.sync_checkpoint("a", INBOX, INBOX_NAME, 8), (None, false));

	store.sync_checkpoint("a", SENT, "Sent Items", 8);
	store.advance_sync_checkpoint("a", SENT, 8, 35);
	assert_eq!(store.sync_checkpoint("a", SENT, "Sent", 8), (None, true));
}

#[test]
fn stale_unversioned_reference_does_not_bind_to_a_reused_uid() {
	let store = Store::in_memory();
	let raw = b"From: someone@example.test\r\nSubject: fixture\r\n\r\nbody\r\n";
	let r = ServerRef {
		uid: Some(4),
		uid_validity: None,
		folder: INBOX.into(),
		message_id: "old".into(),
	};
	store.sync_checkpoint("a", INBOX, INBOX_NAME, 7);
	store.insert("a", INBOX, r.uid, false, true, &mail_parse::parse(raw, "old").unwrap());
	assert_eq!(store.bound_uid_validity("a", &r), Some(7));
	store.sync_checkpoint("a", INBOX, INBOX_NAME, 8);
	store.insert("a", INBOX, r.uid, false, true, &mail_parse::parse(raw, "new").unwrap());
	assert_eq!(store.bound_uid_validity("a", &r), None);
}

#[tokio::test]
async fn completed_arrival_is_visible_when_later_fetch_fails_and_retry_does_not_skip() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let account = account();
		let (shared, events) = state(&account);
		shared.store().set_meta("synced:a", "1");
		shared.store().sync_checkpoint("a", INBOX, INBOX_NAME, 7);
		shared.store().advance_sync_checkpoint("a", INBOX, 7, 20);
		let mailbox = async_imap::types::Mailbox {
			uid_validity: Some(7),
			uid_next: Some(22),
			..Default::default()
		};
		let (mut session, server) = script(vec![
			login(),
			step("UID SEARCH UID 20:21", "* SEARCH 20 21\r\n@tag@ OK search\r\n"),
			step(
				"UID FETCH 20,21 (UID RFC822.SIZE)",
				"* 1 FETCH (UID 20 RFC822.SIZE 100)\r\n* 2 FETCH (UID 21 RFC822.SIZE 2000000)\r\n@tag@ OK sizes\r\n",
			),
			step("UID FETCH 20 (UID FLAGS BODY.PEEK[])", &body(20, false)),
			step(
				"UID FETCH 21 (UID FLAGS BODY.PEEK[HEADER])",
				"@tag@ NO fetch failed\r\n",
			),
			step("UID SEARCH UID 21", "* SEARCH 21\r\n@tag@ OK present\r\n"),
		])
		.await;
		assert!(sync_new(
			&shared,
			&mut session,
			&account,
			(INBOX, INBOX_NAME),
			&mailbox,
			&mut false,
			&mut DeliveryRetry::default(),
		)
		.await
		.unwrap());
		server.await.unwrap();
		assert_eq!(shared.store().sync_uids("a", INBOX, 1, 100, None), [20]);
		assert_eq!(shared.store().sync_checkpoint("a", INBOX, INBOX_NAME, 7).0, Some(21));
		assert!(events
			.lock()
			.unwrap()
			.iter()
			.any(|e| matches!(e, Event::Changed { .. })));
		let arrivals = || {
			events
				.lock()
				.unwrap()
				.iter()
				.filter(|e| matches!(e, Event::Notify { .. }))
				.count()
		};
		assert_eq!(arrivals(), 1);

		let (mut session, server) = script(vec![
			login(),
			step("UID SEARCH UID 21:21", "* SEARCH 21\r\n@tag@ OK search\r\n"),
			step(
				"UID FETCH 21 (UID RFC822.SIZE)",
				"* 2 FETCH (UID 21 RFC822.SIZE 2000000)\r\n@tag@ OK sizes\r\n",
			),
			step("UID FETCH 21 (UID FLAGS BODY.PEEK[HEADER])", &body(21, true)),
		])
		.await;
		assert!(sync_new(
			&shared,
			&mut session,
			&account,
			(INBOX, INBOX_NAME),
			&mailbox,
			&mut false,
			&mut DeliveryRetry::default(),
		)
		.await
		.unwrap());
		server.await.unwrap();
		assert_eq!(shared.store().sync_uids("a", INBOX, 1, 100, None), [20, 21]);
		assert_eq!(shared.store().sync_checkpoint("a", INBOX, INBOX_NAME, 7).0, Some(22));
		assert_eq!(arrivals(), 2);
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn lost_delivery_batch_does_not_starve_healthy_uids_on_reconnect() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		for lose_sizes in [false, true] {
			let account = account();
			let (shared, _) = state(&account);
			let mut retry = DeliveryRetry::default();
			shared.store().sync_checkpoint("a", INBOX, INBOX_NAME, 7);
			shared.store().advance_sync_checkpoint("a", INBOX, 7, 20);
			let mut mailbox = async_imap::types::Mailbox {
				uid_validity: Some(7),
				uid_next: Some(22),
				..Default::default()
			};
			let mut steps = vec![
				login(),
				step("UID SEARCH UID 20:21", "* SEARCH 20 21\r\n@tag@ OK search\r\n"),
			];
			let size = "* 1 FETCH (UID 20 RFC822.SIZE 100)\r\n* 2 FETCH (UID 21 RFC822.SIZE 100)\r\n";
			if lose_sizes {
				steps.push(step("UID FETCH 20,21 (UID RFC822.SIZE)", size));
			} else {
				steps.push(step(
					"UID FETCH 20,21 (UID RFC822.SIZE)",
					&format!("{size}@tag@ OK sizes\r\n"),
				));
				let row = body(21, false);
				steps.push(step(
					"UID FETCH 20,21 (UID FLAGS BODY.PEEK[])",
					row.split_once("@tag@").unwrap().0,
				));
			}
			let (mut session, server) = script(steps).await;
			assert!(sync_new(
				&shared,
				&mut session,
				&account,
				(INBOX, INBOX_NAME),
				&mailbox,
				&mut false,
				&mut retry
			)
			.await
			.is_err());
			server.await.unwrap();
			assert!(shared.store().sync_uids("a", INBOX, 20, 22, None).is_empty());

			for new_uid in [22, 23] {
				mailbox.uid_next = Some(new_uid + 1);
				let mut steps = vec![
					login(),
					step(
						&format!("UID SEARCH UID 20:{new_uid}"),
						&format!("* SEARCH 20 21 {new_uid}\r\n@tag@ OK search\r\n"),
					),
					step(
						&format!("UID FETCH {new_uid} (UID RFC822.SIZE)"),
						&format!("* 1 FETCH (UID {new_uid} RFC822.SIZE 100)\r\n@tag@ OK size\r\n"),
					),
					step(
						&format!("UID FETCH {new_uid} (UID FLAGS BODY.PEEK[])"),
						&body(new_uid, false),
					),
				];
				if new_uid == 22 {
					steps.extend([
						step(
							"UID FETCH 21 (UID RFC822.SIZE)",
							"* 1 FETCH (UID 21 RFC822.SIZE 100)\r\n@tag@ OK size\r\n",
						),
						step("UID FETCH 21 (UID FLAGS BODY.PEEK[])", &body(21, false)),
					]);
				}
				steps.push(step(
					"UID FETCH 20 (UID RFC822.SIZE)",
					if lose_sizes {
						""
					} else {
						"* 1 FETCH (UID 20 RFC822.SIZE 100)\r\n@tag@ OK size\r\n"
					},
				));
				if !lose_sizes {
					steps.push(step("UID FETCH 20 (UID FLAGS BODY.PEEK[])", ""));
				}
				let (mut session, server) = script(steps).await;
				assert!(sync_new(
					&shared,
					&mut session,
					&account,
					(INBOX, INBOX_NAME),
					&mailbox,
					&mut false,
					&mut retry
				)
				.await
				.is_err());
				server.await.unwrap();
				let store = shared.store();
				assert_eq!(
					store.sync_uids("a", INBOX, 20, u32::MAX, None),
					(21..=new_uid).collect::<Vec<_>>()
				);
				assert_eq!(store.sync_checkpoint("a", INBOX, INBOX_NAME, 7).0, Some(20));
			}
		}
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn split_delivery_publishes_the_left_body_before_the_right_disconnects() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let account = account();
		let (shared, _) = state(&account);
		shared.store().sync_checkpoint("a", INBOX, INBOX_NAME, 7);
		shared.store().advance_sync_checkpoint("a", INBOX, 7, 1);
		let mailbox = async_imap::types::Mailbox {
			uid_validity: Some(7),
			uid_next: Some(3),
			..Default::default()
		};
		let (mut session, server) = script(vec![
			login(),
			step("UID SEARCH UID 1:2", "* SEARCH 1 2\r\n@tag@ OK search\r\n"),
			step(
				"UID FETCH 1,2 (UID RFC822.SIZE)",
				"* 1 FETCH (UID 1 RFC822.SIZE 100)\r\n* 2 FETCH (UID 2 RFC822.SIZE 100)\r\n@tag@ OK sizes\r\n",
			),
			step("UID FETCH 1,2 (UID FLAGS BODY.PEEK[])", "@tag@ NO split\r\n"),
			step("UID FETCH 1 (UID FLAGS BODY.PEEK[])", &body(1, false)),
			step("UID FETCH 2 (UID FLAGS BODY.PEEK[])", ""),
		])
		.await;
		assert!(sync_new(
			&shared,
			&mut session,
			&account,
			(INBOX, INBOX_NAME),
			&mailbox,
			&mut false,
			&mut DeliveryRetry::default(),
		)
		.await
		.is_err());
		server.await.unwrap();
		assert_eq!(shared.store().sync_uids("a", INBOX, 1, 2, None), [1]);
		assert_eq!(shared.store().sync_checkpoint("a", INBOX, INBOX_NAME, 7).0, Some(1));
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn uidvalidity_reset_keeps_membership_until_a_verified_rebind_or_absence() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let account = account();
		let (shared, _) = state(&account);
		let since = now() - SYNC_DAYS * 86_400;
		{
			let store = shared.store();
			store.sync_checkpoint("a", INBOX, INBOX_NAME, 7);
			for (uid, id) in [(1, "old-kept"), (2, "old-gone")] {
				let msg = Parsed {
					message_id: id.into(),
					date: since - 86_400,
					..Default::default()
				};
				store.insert("a", INBOX, Some(uid), false, true, &msg);
			}
		}
		let mailbox = async_imap::types::Mailbox {
			uid_validity: Some(8),
			uid_next: Some(3),
			..Default::default()
		};
		let query = format!("UID SEARCH UID 1:2 SINCE {}", imap_date(since));
		let (mut session, server) = script(vec![login(), step(&query, "@tag@ NO search failed\r\n")]).await;
		assert!(sync_new(
			&shared,
			&mut session,
			&account,
			(INBOX, INBOX_NAME),
			&mailbox,
			&mut false,
			&mut DeliveryRetry::default(),
		)
		.await
		.is_err());
		server.await.unwrap();
		for id in ["old-kept", "old-gone"] {
			assert!(shared.store().thread_row(&account.as_ref(), id, true).is_some());
		}
		assert!(shared.store().sync_uids("a", INBOX, 1, 2, None).is_empty());

		let (mut session, server) = script(vec![
			login(),
			step(
				"UID SEARCH HEADER Message-ID \"<old-kept>\"",
				"* SEARCH 2\r\n@tag@ OK found\r\n",
			),
			step(
				"UID FETCH 2 (UID FLAGS)",
				"* 1 FETCH (UID 2 FLAGS (\\Seen))\r\n@tag@ OK flags\r\n",
			),
			step(
				"UID SEARCH HEADER Message-ID \"<old-gone>\"",
				"* SEARCH\r\n@tag@ OK gone\r\n",
			),
		])
		.await;
		let selected = SelectedMailbox {
			folder: INBOX,
			server: INBOX_NAME,
			validity: 8,
		};
		rebind_stale(&shared, &mut session, "a", selected).await.unwrap();
		server.await.unwrap();
		let store = shared.store();
		assert_eq!(store.message_uid("a", INBOX, "old-kept"), Some(2));
		assert!(!store.thread_row(&account.as_ref(), "old-kept", true).unwrap().unread);
		assert_eq!(store.refs("a", "old-gone")[0].folder, ARCHIVE);
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn maintenance_cannot_reconcile_new_generation_after_stale_rebind() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let (account, listener) = listen().await;
		let (shared, _) = state(&account);
		{
			let store = shared.store();
			store.sync_checkpoint("a", INBOX, INBOX_NAME, 6);
			let old = Parsed {
				message_id: "old".into(),
				date: now(),
				..Default::default()
			};
			store.insert("a", INBOX, Some(1), false, true, &old);
			store.sync_checkpoint("a", INBOX, INBOX_NAME, 7);
		}
		let requested = Notify::new();
		requested.notify_one();
		let server = async {
			let selected = "* 0 EXISTS\r\n* OK [UIDVALIDITY 7] selected\r\n@tag@ OK examine\r\n";
			let mut io = flag_connection(&listener, selected).await;
			let tag = expect_command(&mut io, "UID SEARCH HEADER Message-ID \"<old>\"").await;
			{
				let store = shared.store();
				store.sync_checkpoint("a", INBOX, INBOX_NAME, 8);
				let new = Parsed {
					message_id: "new".into(),
					date: now(),
					..Default::default()
				};
				store.insert("a", INBOX, Some(1), false, true, &new);
			}
			io.write_all(format!("* SEARCH\r\n{tag} OK empty\r\n").as_bytes())
				.await
				.unwrap();
			let mut line = String::new();
			assert_eq!(io.read_line(&mut line).await.unwrap(), 0, "stale session issued {line}");
		};
		tokio::select! {
			() = maintain_inbox(&shared, &account, &requested) => unreachable!(),
			() = server => {}
		}
		let store = shared.store();
		assert_eq!(store.message_uid("a", INBOX, "new"), Some(1));
		assert!(store.thread_row(&account.as_ref(), "new", true).unwrap().unread);
		assert_eq!(store.refs("a", "old")[0].folder, INBOX);
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn synthetic_mail_stays_visible_through_incomplete_rebuild_and_archives_after_redelivery() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let account = account();
		let (shared, _) = state(&account);
		let old_id = "1.7.inbox@a";
		let old = Parsed {
			message_id: old_id.into(),
			date: now(),
			text: Some("cached old body".into()),
			..Default::default()
		};
		shared.store().sync_checkpoint("a", INBOX, INBOX_NAME, 7);
		shared.store().insert("a", INBOX, Some(1), false, true, &old);
		let mailbox = async_imap::types::Mailbox {
			uid_validity: Some(8),
			uid_next: Some(2),
			..Default::default()
		};
		let search = format!("UID SEARCH UID 1:1 SINCE {}", imap_date(now() - SYNC_DAYS * 86_400));
		let (mut session, server) = script(vec![login(), step(&search, "@tag@ NO search failed\r\n")]).await;
		assert!(sync_new(
			&shared,
			&mut session,
			&account,
			(INBOX, INBOX_NAME),
			&mailbox,
			&mut false,
			&mut DeliveryRetry::default(),
		)
		.await
		.is_err());
		server.await.unwrap();
		assert_eq!(shared.store().refs("a", old_id)[0].folder, INBOX);
		assert_eq!(shared.store().message_uid("a", INBOX, old_id), None);
		let (mut session, server) = script(vec![
			login(),
			step(&search, "* SEARCH 1\r\n@tag@ OK search\r\n"),
			step(
				"UID FETCH 1 (UID RFC822.SIZE)",
				"* 1 FETCH (UID 1 RFC822.SIZE 100)\r\n@tag@ OK size\r\n",
			),
			step("UID FETCH 1 (UID FLAGS BODY.PEEK[])", "@tag@ NO missing body\r\n"),
			step("UID SEARCH UID 1", "* SEARCH 1\r\n@tag@ OK present\r\n"),
		])
		.await;
		assert!(!sync_new(
			&shared,
			&mut session,
			&account,
			(INBOX, INBOX_NAME),
			&mailbox,
			&mut false,
			&mut DeliveryRetry::default(),
		)
		.await
		.unwrap());
		server.await.unwrap();
		assert_eq!(shared.store().refs("a", old_id)[0].folder, INBOX);

		let raw = "From: alice@example.test\r\nSubject: New message\r\n\r\nnew body";
		let body = format!(
			"* 1 FETCH (UID 1 FLAGS () BODY[] {{{}}}\r\n{raw})\r\n@tag@ OK body\r\n",
			raw.len()
		);
		let (mut session, server) = script(vec![
			login(),
			step("UID SEARCH UID 1:1", "* SEARCH 1\r\n@tag@ OK search\r\n"),
			step(
				"UID FETCH 1 (UID RFC822.SIZE)",
				"* 1 FETCH (UID 1 RFC822.SIZE 100)\r\n@tag@ OK size\r\n",
			),
			step("UID FETCH 1 (UID FLAGS BODY.PEEK[])", &body),
		])
		.await;
		assert!(sync_new(
			&shared,
			&mut session,
			&account,
			(INBOX, INBOX_NAME),
			&mailbox,
			&mut false,
			&mut DeliveryRetry::default(),
		)
		.await
		.unwrap());
		server.await.unwrap();
		let store = shared.store();
		let cached = &store.thread("a", old_id)[0];
		assert_eq!(cached.folder, ARCHIVE);
		assert_eq!(cached.text.as_deref(), Some("cached old body"));
		assert_eq!(store.message_uid("a", INBOX, "1.8.inbox@a"), Some(1));
		assert_eq!(store.sync_uids("a", INBOX, 1, u32::MAX, None), [1]);
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn replacement_sent_mailbox_does_not_merge_reused_uid_at_same_validity() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let account = account();
		let (shared, _) = state(&account);
		let old_id = "1.7:U2VudA.sent@a";
		let old = Parsed {
			message_id: old_id.into(),
			date: now(),
			text: Some("old copy".into()),
			..Default::default()
		};
		shared.store().sync_checkpoint("a", SENT, "Sent", 7);
		shared.store().insert("a", SENT, Some(1), true, true, &old);
		let mailbox = async_imap::types::Mailbox {
			uid_validity: Some(7),
			uid_next: Some(2),
			..Default::default()
		};
		let search = format!("UID SEARCH UID 1:1 SINCE {}", imap_date(now() - SYNC_DAYS * 86_400));
		let raw = "From: me@example.test\r\nSubject: Replacement\r\n\r\nnew copy";
		let body = format!(
			"* 1 FETCH (UID 1 FLAGS (\\Seen) BODY[] {{{}}}\r\n{raw})\r\n@tag@ OK body\r\n",
			raw.len()
		);
		let (mut session, server) = script(vec![
			login(),
			step(&search, "* SEARCH 1\r\n@tag@ OK search\r\n"),
			step(
				"UID FETCH 1 (UID RFC822.SIZE)",
				"* 1 FETCH (UID 1 RFC822.SIZE 100)\r\n@tag@ OK size\r\n",
			),
			step("UID FETCH 1 (UID FLAGS BODY.PEEK[])", &body),
		])
		.await;
		assert!(sync_new(
			&shared,
			&mut session,
			&account,
			(SENT, "Sent2"),
			&mailbox,
			&mut false,
			&mut DeliveryRetry::default(),
		)
		.await
		.unwrap());
		server.await.unwrap();
		let store = shared.store();
		let cached = &store.thread("a", old_id)[0];
		assert_eq!(cached.folder, ARCHIVE);
		assert_eq!(cached.text.as_deref(), Some("old copy"));
		assert_eq!(store.message_uid("a", SENT, "1.7:U2VudDI.sent@a"), Some(1));
		assert_eq!(store.sync_uids("a", SENT, 1, u32::MAX, None), [1]);
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn empty_rebuild_archives_stale_synthetic_mail_but_preserves_pending_intent() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let account = account();
		let (shared, _) = state(&account);
		let protected = "2.7.inbox@a";
		let action = {
			let store = shared.store();
			store.sync_checkpoint("a", INBOX, INBOX_NAME, 7);
			for (uid, id) in [(1, "1.7.inbox@a"), (2, protected)] {
				let msg = Parsed {
					message_id: id.into(),
					date: now(),
					..Default::default()
				};
				store.insert("a", INBOX, Some(uid), true, true, &msg);
			}
			let refs = store.inbox_refs("a", protected);
			store.queue_action("a", "seen", &refs);
			store.actions("a")[0].id
		};
		let mailbox = async_imap::types::Mailbox {
			uid_validity: Some(8),
			uid_next: Some(1),
			..Default::default()
		};
		let (mut session, server) = script(vec![login()]).await;
		assert!(!sync_new(
			&shared,
			&mut session,
			&account,
			(INBOX, INBOX_NAME),
			&mailbox,
			&mut false,
			&mut DeliveryRetry::default(),
		)
		.await
		.unwrap());
		server.await.unwrap();
		{
			let store = shared.store();
			assert_eq!(store.initial_inbox_upper("a", 8), Some(0));
			assert_eq!(store.refs("a", "1.7.inbox@a")[0].folder, ARCHIVE);
			assert_eq!(store.refs("a", protected)[0].folder, INBOX);
			assert!(!store.thread_row(&account.as_ref(), protected, true).unwrap().unread);
			assert_eq!(store.actions("a")[0].id, action);
			store.action_done("a", action);
		}
		assert!(!sync_new(
			&shared,
			&mut session,
			&account,
			(INBOX, INBOX_NAME),
			&mailbox,
			&mut false,
			&mut DeliveryRetry::default(),
		)
		.await
		.unwrap());
		assert_eq!(shared.store().refs("a", protected)[0].folder, ARCHIVE);
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn missing_fetch_data_only_counts_as_gone_if_search_confirms_it() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let (mut session, server) = script(vec![
			login(),
			step("UID SEARCH UID 8", "* SEARCH 8\r\n@tag@ OK search\r\n"),
			step("UID SEARCH UID 8", "* SEARCH\r\n@tag@ OK search\r\n"),
			step("UID SEARCH UID 8", "@tag@ NO search failed\r\n"),
			step("UID SEARCH UID 8", "@tag@ BAD invalid command\r\n"),
		])
		.await;
		assert!(confirmed_absent(&mut session, &[]).await.unwrap().is_empty());
		assert!(confirmed_absent(&mut session, &[8]).await.unwrap().is_empty());
		assert_eq!(confirmed_absent(&mut session, &[8]).await.unwrap(), [8]);
		assert!(confirmed_absent(&mut session, &[8]).await.unwrap().is_empty());
		assert!(matches!(confirmed_absent(&mut session, &[8]).await, Err(e) if e.starts_with("UID SEARCH:")));
		server.await.unwrap();
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn flag_and_expunge_changes_publish_without_arrivals() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let account = account();
		let (shared, events) = state(&account);
		let selected = SelectedMailbox {
			folder: INBOX,
			server: INBOX_NAME,
			validity: 7,
		};
		shared.store().sync_checkpoint("a", INBOX, INBOX_NAME, 7);
		for uid in [1, 2] {
			let mut msg = mail_parse::parse(
				b"From: someone@example.test\r\nSubject: fixture\r\n\r\nbody\r\n",
				&format!("fixture-{uid}"),
			)
			.unwrap();
			msg.date = now();
			shared.store().insert("a", INBOX, Some(uid), false, true, &msg);
		}
		let (mut session, server) = script(vec![
			login(),
			step(
				"UID FETCH 1,2 (UID FLAGS)",
				"* 1 FETCH (UID 1 FLAGS (\\Seen))\r\n@tag@ OK flags\r\n",
			),
			step("UID SEARCH UID 2", "* SEARCH\r\n@tag@ OK gone\r\n"),
		])
		.await;
		assert!(reconcile_flags(&shared, &mut session, "a", selected).await.unwrap());
		server.await.unwrap();
		assert_eq!(shared.store().sync_uids("a", INBOX, 1, 10, None), [1]);
		let row = shared.store().thread_row(&account.as_ref(), "fixture-1", true).unwrap();
		assert!(!row.unread);
		assert!(events
			.lock()
			.unwrap()
			.iter()
			.any(|e| matches!(e, Event::Changed { .. })));

		let (mut broken, server) = script(vec![login(), step("UID FETCH 1 (UID FLAGS)", "")]).await;
		assert!(matches!(
			reconcile_flags(&shared, &mut broken, "a", selected).await,
			Err(e) if e.starts_with("connection: FETCH FLAGS:")
		));
		server.await.unwrap();
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn idle_handshake_delivers_precontinuation_updates_and_recognizes_rejection() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		for (notice, flags) in [
			("* 2 EXISTS", false),
			("* 1 FETCH (FLAGS (\\Seen))", true),
			("* 1 EXPUNGE", true),
		] {
			let (session, server) = script(vec![
				login(),
				step("IDLE", &format!("{notice}\r\n+ idling\r\n")),
				step("DONE", "@tag@ OK done\r\n"),
			])
			.await;
			let reply = wait_idle(session, &Notify::new(), 1, Instant::now() + TEST_TIMEOUT)
				.await
				.unwrap();
			assert_eq!(reply.map(|(_, reconcile)| reconcile), Some(flags));
			server.await.unwrap();
		}
		for status in ["NO", "BAD"] {
			let (session, server) = script(vec![
				login(),
				step("IDLE", &format!("@tag@ {status} not supported\r\n")),
			])
			.await;
			assert!(wait_idle(session, &Notify::new(), 1, Instant::now() + TEST_TIMEOUT)
				.await
				.unwrap()
				.is_none());
			server.await.unwrap();
		}
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn idle_stops_at_absolute_deadline_even_if_keepalives_are_buffered() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let (session, server) = script(vec![
			login(),
			step("IDLE", "+ idling\r\n* OK keep-alive\r\n* OK still here\r\n"),
			step("DONE", "@tag@ OK done\r\n"),
		])
		.await;
		let reply = wait_idle(session, &Notify::new(), 0, Instant::now()).await.unwrap();
		assert_eq!(reply.map(|(_, reconcile)| reconcile), Some(false));
		server.await.unwrap();
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn reconnect_interrupts_a_stalled_session_and_resumes_immediately() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		use tokio::io::AsyncReadExt;

		let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
		let mut account = account();
		account.imap_host = "127.0.0.1".into();
		account.imap_port = listener.local_addr().unwrap().port();
		let (shared, _) = state(&account);
		let reconnect = Arc::new(Notify::new());
		let task = tokio::spawn(account_task(
			Arc::new(shared),
			account,
			Arc::new(Notify::new()),
			reconnect.clone(),
		));

		let (mut stalled, _) = listener.accept().await.unwrap();
		reconnect.notify_one();
		assert_eq!(stalled.read(&mut [0]).await.unwrap(), 0);
		let (mut replacement, _) = listener.accept().await.unwrap();
		replacement.write_all(b"* OK ready\r\n").await.unwrap();
		let mut login = String::new();
		BufReader::new(replacement).read_line(&mut login).await.unwrap();
		assert!(login.trim_end().ends_with(" LOGIN \"me\" \"\""));
		task.abort();
		assert!(task.await.unwrap_err().is_cancelled());
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn inbox_snapshots_observe_draft_edits_in_command_order() {
	let (shared, events) = state(&account());
	let (commands, rx) = mpsc::unbounded_channel();
	let send = |req| {
		commands
			.send(Command::Page {
				ws: "work".into(),
				accounts: vec!["a".into()],
				req,
			})
			.unwrap();
	};
	for subject in ["First snapshot", "Second snapshot"] {
		send(PageRequest::SaveDraft {
			draft: Draft {
				key: "new:k".into(),
				account: "a".into(),
				mode: "new".into(),
				subject: subject.into(),
				..Default::default()
			},
			keep_attachments: false,
		});
		send(PageRequest::Inbox);
	}
	drop(commands);
	run(Arc::new(shared), rx).await;
	let events = events.lock().unwrap();
	let replies: Vec<_> = events
		.iter()
		.filter_map(|event| match event {
			Event::ToPage { script, .. } if script.contains(".inbox(") => Some(script),
			_ => None,
		})
		.collect();
	assert_eq!(replies.len(), 2);
	assert!(replies[0].contains("First snapshot") && !replies[0].contains("Second snapshot"));
	assert!(replies[1].contains("Second snapshot") && !replies[1].contains("First snapshot"));
}

#[tokio::test]
async fn reconnect_finishes_a_copy_based_move_without_starting_the_next_mutation() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
		let mut account = account();
		account.imap_host = "127.0.0.1".into();
		account.imap_port = listener.local_addr().unwrap().port();
		account.password = "pw".into();
		let (shared, _) = state(&account);
		shared.folders.lock().unwrap().insert(
			"a".into(),
			Folders {
				archive: "Archive".into(),
				junk: None,
				sent: None,
				can_move: false,
				can_uid_expunge: true,
			},
		);
		let refs = [ServerRef {
			uid: Some(7),
			uid_validity: Some(5),
			folder: INBOX.into(),
			message_id: "m@x".into(),
		}];
		shared.store().queue_action("a", "archive", &refs);
		shared.store().queue_action("a", "seen", &refs);
		let shared = Arc::new(shared);
		let reconnect = Arc::new(Notify::new());
		let task = tokio::spawn(account_task(
			shared.clone(),
			account,
			Arc::new(Notify::new()),
			reconnect.clone(),
		));
		let (socket, _) = listener.accept().await.unwrap();
		let mut io = BufReader::new(socket);
		io.write_all(b"* OK ready\r\n").await.unwrap();
		for (command, reply) in [
			login(),
			step(
				"SELECT \"INBOX\"",
				"* 1 EXISTS\r\n* OK [UIDVALIDITY 5] stable\r\n@tag@ OK selected\r\n",
			),
			step("UID COPY 7 \"Archive\"", "@tag@ OK copied\r\n"),
			step("UID STORE 7 +FLAGS.SILENT (\\Deleted)", "@tag@ OK marked\r\n"),
			step("UID EXPUNGE 7", "@tag@ OK expunged\r\n"),
		] {
			let mut line = String::new();
			io.read_line(&mut line).await.unwrap();
			let (tag, actual) = line.trim_end().split_once(' ').unwrap();
			assert_eq!(actual, command);
			if command.starts_with("UID COPY") {
				reconnect.notify_one();
				tokio::task::yield_now().await;
			}
			io.write_all(reply.replace("@tag@", tag).as_bytes()).await.unwrap();
		}
		assert_eq!(io.read_line(&mut String::new()).await.unwrap(), 0);
		let (_replacement, _) = listener.accept().await.unwrap();
		let remaining = shared.store().actions("a");
		assert_eq!(remaining.len(), 1);
		assert_eq!(remaining[0].kind, "seen");
		task.abort();
		assert!(task.await.unwrap_err().is_cancelled());
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn initial_delivery_publishes_later_batches_and_retains_missing_uids() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let account = account();
		let (shared, events) = state(&account);
		let mailbox = async_imap::types::Mailbox {
			uid_validity: Some(7),
			uid_next: Some(52),
			..Default::default()
		};
		let first: Vec<_> = (1..=50).collect();
		let search = (1..=51).map(|u| u.to_string()).collect::<Vec<_>>().join(" ");
		let sizes = concat!(
			"* 2 FETCH (UID 2 RFC822.SIZE 100)\r\n",
			"* 3 FETCH (UID 3 RFC822.SIZE 100)\r\n",
			"* 4 FETCH (UID 4 RFC822.SIZE 2000000)\r\n",
			"@tag@ OK sizes\r\n",
		);
		let missing: Vec<_> = first.iter().copied().filter(|u| !(2..=4).contains(u)).collect();
		let (mut session, server) = script(vec![
			login(),
			step(
				&format!("UID SEARCH UID 1:51 SINCE {}", imap_date(now() - SYNC_DAYS * 86_400)),
				&format!("* SEARCH {search}\r\n@tag@ OK search\r\n"),
			),
			step(&format!("UID FETCH {} (UID RFC822.SIZE)", uid_set(&first)), sizes),
			step("UID FETCH 2,3 (UID FLAGS BODY.PEEK[])", "@tag@ NO rejected group\r\n"),
			step(
				"UID FETCH 2 (UID FLAGS BODY.PEEK[])",
				"* 2 FETCH (UID 2 FLAGS () BODY[] NIL)\r\n@tag@ OK incomplete\r\n",
			),
			step("UID FETCH 3 (UID FLAGS BODY.PEEK[])", &body(3, false)),
			step("UID SEARCH UID 2", "* SEARCH 2\r\n@tag@ OK present\r\n"),
			step(
				"UID FETCH 4 (UID FLAGS BODY.PEEK[HEADER])",
				"* 4 FETCH (UID 4 FLAGS () BODY[HEADER] {0}\r\n)\r\n@tag@ OK empty header\r\n",
			),
			step("UID SEARCH UID 4", "* SEARCH 4\r\n@tag@ OK present\r\n"),
			step(
				&format!("UID SEARCH UID {}", uid_set(&missing)),
				"* SEARCH 1\r\n@tag@ OK one present\r\n",
			),
			step(
				"UID FETCH 51 (UID RFC822.SIZE)",
				"* 1 FETCH (UID 51 RFC822.SIZE 100)\r\n@tag@ OK size\r\n",
			),
			step("UID FETCH 51 (UID FLAGS BODY.PEEK[])", &body(51, false)),
		])
		.await;
		let mut flags = false;
		assert!(sync_new(
			&shared,
			&mut session,
			&account,
			(INBOX, INBOX_NAME),
			&mailbox,
			&mut flags,
			&mut DeliveryRetry::default(),
		)
		.await
		.unwrap());
		server.await.unwrap();
		assert!(!flags);
		assert_eq!(shared.store().sync_uids("a", INBOX, 1, 51, None), [3, 51]);
		assert_eq!(shared.store().sync_checkpoint("a", INBOX, INBOX_NAME, 7).0, Some(1));
		let events = events.lock().unwrap();
		assert!(events.iter().any(|e| matches!(e, Event::Changed { .. })));
		assert!(!events.iter().any(|e| matches!(e, Event::Notify { .. })));
	})
	.await
	.unwrap();
}

fn action_folders(can_move: bool) -> Folders {
	Folders {
		archive: "Archive".into(),
		junk: Some("Junk".into()),
		sent: None,
		can_move,
		can_uid_expunge: true,
	}
}

fn select_inbox(validity: u32) -> (String, String) {
	step(
		"SELECT \"INBOX\"",
		&format!("* 1 EXISTS\r\n* OK [UIDVALIDITY {validity}] stable\r\n@tag@ OK selected\r\n"),
	)
}

fn action_ref(message_id: &str, uid_validity: Option<u32>) -> ServerRef {
	ServerRef {
		uid: Some(7),
		uid_validity,
		folder: INBOX.into(),
		message_id: message_id.into(),
	}
}

#[tokio::test]
async fn rejected_archive_refetches_the_inbox_uid_below_the_checkpoint() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let account = account();
		let (shared, events) = state(&account);
		{
			let store = shared.store();
			store.sync_checkpoint("a", INBOX, INBOX_NAME, 5);
			store.advance_sync_checkpoint("a", INBOX, 5, 50);
			let parsed = mail_parse::parse(
				b"From: Alice <alice@example.test>\r\nSubject: Original\r\nMessage-ID: <m7@example.test>\r\n\r\nhello",
				"unused",
			)
			.unwrap();
			store.insert("a", INBOX, Some(7), false, true, &parsed);
			store.move_local("a", std::slice::from_ref(&parsed.message_id), ARCHIVE);
			store.queue_action("a", "archive", &[action_ref(&parsed.message_id, Some(5))]);
		}
		let (mut session, server) = script(vec![
			login(),
			select_inbox(5),
			step("UID MOVE 7 \"Archive\"", "@tag@ NO not allowed\r\n"),
			step("UID SEARCH UID 7:49", "* SEARCH 7\r\n@tag@ OK present\r\n"),
			step(
				"UID FETCH 7 (UID RFC822.SIZE)",
				"* 1 FETCH (UID 7 RFC822.SIZE 100)\r\n@tag@ OK size\r\n",
			),
			step("UID FETCH 7 (UID FLAGS BODY.PEEK[])", &body(7, false)),
		])
		.await;
		let wake = Notify::new();
		assert!(
			!run_actions(&shared, &mut session, &account, &action_folders(true), &wake)
				.await
				.unwrap()
		);
		assert!(shared.store().actions("a").is_empty());
		assert_eq!(shared.store().sync_checkpoint("a", INBOX, INBOX_NAME, 5).0, Some(7));
		let mailbox = async_imap::types::Mailbox {
			uid_validity: Some(5),
			uid_next: Some(50),
			..Default::default()
		};
		assert!(sync_new(
			&shared,
			&mut session,
			&account,
			(INBOX, INBOX_NAME),
			&mailbox,
			&mut false,
			&mut DeliveryRetry::default(),
		)
		.await
		.unwrap());
		server.await.unwrap();
		assert_eq!(shared.store().sync_uids("a", INBOX, 1, 49, None), [7]);
		assert!(events.lock().unwrap().iter().any(|e| matches!(e, Event::Toast { .. })));
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn rejected_seen_refreshes_old_mail_without_overwriting_newer_intent() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		for (newer, reset) in [(false, false), (true, false), (false, true)] {
			let (account, listener) = listen().await;
			let (shared, _) = state(&account);
			let reference = ServerRef {
				uid: Some(1),
				uid_validity: Some(7),
				folder: INBOX.into(),
				message_id: "old".into(),
			};
			{
				let store = shared.store();
				store.sync_checkpoint("a", INBOX, INBOX_NAME, 7);
				let msg = Parsed {
					message_id: "old".into(),
					date: now() - (SYNC_DAYS + 1) * 86_400,
					..Default::default()
				};
				store.insert("a", INBOX, Some(1), true, true, &msg);
				store.queue_action("a", "seen", std::slice::from_ref(&reference));
			}
			let (mut session, server) = script(vec![
				login(),
				select_inbox(7),
				step("UID STORE 1 +FLAGS.SILENT (\\Seen)", "@tag@ NO read-only\r\n"),
			])
			.await;
			assert!(
				!run_actions(&shared, &mut session, &account, &action_folders(true), &Notify::new())
					.await
					.unwrap()
			);
			server.await.unwrap();
			assert_eq!(shared.store().actions("a")[0].kind, "refresh_flags");
			let requested = Notify::new();
			requested.notify_one();
			let network = async {
				let selected = "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] stable\r\n@tag@ OK selected\r\n";
				let mut io = flag_connection(&listener, selected).await;
				let tag = expect_command(&mut io, "UID FETCH 1 (UID FLAGS)").await;
				if newer {
					let store = shared.store();
					store.queue_action("a", "seen", std::slice::from_ref(&reference));
				} else if reset {
					let store = shared.store();
					store.sync_checkpoint("a", INBOX, INBOX_NAME, 8);
					let msg = Parsed {
						message_id: "old".into(),
						date: now(),
						..Default::default()
					};
					store.insert("a", INBOX, Some(1), true, true, &msg);
				}
				io.write_all(format!("* 1 FETCH (UID 1 FLAGS ())\r\n{tag} OK flags\r\n").as_bytes())
					.await
					.unwrap();
				// A completed pass closes the maintenance connection.
				let mut line = String::new();
				assert_eq!(io.read_line(&mut line).await.unwrap(), 0);
			};
			tokio::select! {
				() = maintain_inbox(&shared, &account, &requested) => unreachable!(),
				() = network => {}
			}
			let store = shared.store();
			assert_eq!(
				store.thread_row(&account.as_ref(), "old", true).unwrap().unread,
				!newer && !reset
			);
			let actions = store.actions("a");
			let kinds: Vec<_> = actions.iter().map(|a| a.kind.as_str()).collect();
			if newer {
				assert_eq!(kinds, ["refresh_flags", "seen"]);
			} else if reset {
				assert_eq!(kinds, ["refresh_flags"]);
			} else {
				assert!(kinds.is_empty());
			}
		}
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn legacy_synthetic_action_uses_only_the_matching_generation() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		for validity in [5, 6] {
			let account = account();
			let (shared, events) = state(&account);
			{
				let store = shared.store();
				let parsed =
					mail_parse::parse(b"From: me@example.test\r\nSubject: Legacy\r\n\r\nhello", "7.5.inbox@a").unwrap();
				// Leave the validity absent on disk, as in a legacy queue.
				store.queue_action("a", "archive", &[action_ref(&parsed.message_id, None)]);
				assert_eq!(store.actions("a")[0].refs[0].uid_validity, None);
				store.sync_checkpoint("a", INBOX, INBOX_NAME, 5);
				store.insert("a", INBOX, Some(7), false, true, &parsed);
				store.move_local("a", std::slice::from_ref(&parsed.message_id), ARCHIVE);
			}
			let mut fixture = vec![login(), select_inbox(validity)];
			if validity == 5 {
				fixture.push(step("UID MOVE 7 \"Archive\"", "@tag@ OK moved\r\n"));
			}
			let (mut session, server) = script(fixture).await;
			assert!(
				!run_actions(&shared, &mut session, &account, &action_folders(true), &Notify::new())
					.await
					.unwrap()
			);
			server.await.unwrap();
			assert!(shared.store().actions("a").is_empty());
			assert_eq!(
				events.lock().unwrap().iter().any(|e| matches!(e, Event::Toast { .. })),
				validity != 5
			);
		}
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn copy_disconnect_resumes_only_confirmed_progress() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		for confirmed in [false, true] {
			let account = account();
			let (shared, events) = state(&account);
			shared
				.store()
				.queue_action("a", "archive", &[action_ref("m@x", Some(5))]);
			let folders = action_folders(false);
			let reconnect = Notify::new();
			let (mut session, server) = script(vec![
				login(),
				select_inbox(5),
				step(
					"UID COPY 7 \"Archive\"",
					if confirmed { "@tag@ OK copied\r\n" } else { "" },
				),
			])
			.await;
			assert!(run_actions(&shared, &mut session, &account, &folders, &reconnect)
				.await
				.is_err());
			server.await.unwrap();
			let actions = shared.store().actions("a");
			if confirmed {
				assert!(matches!(
					actions[0].copy.as_ref(),
					Some(CopyProgress::Copied { validity: 5, .. })
				));
				let (mut session, server) = script(vec![
					login(),
					select_inbox(5),
					step("UID STORE 7 +FLAGS.SILENT (\\Deleted)", "@tag@ OK marked\r\n"),
					step("UID EXPUNGE 7", "@tag@ OK expunged\r\n"),
				])
				.await;
				assert!(!run_actions(&shared, &mut session, &account, &folders, &reconnect)
					.await
					.unwrap());
				server.await.unwrap();
			} else {
				assert!(actions.is_empty());
				// A process exit can leave a durable marker before the failure is reported.
				shared
					.store()
					.queue_action("a", "archive", &[action_ref("m@x", Some(5))]);
				let id = shared.store().actions("a")[0].id;
				shared.store().record_copy(id, &CopyProgress::Started);
				let (mut session, server) = script(vec![login()]).await;
				assert!(!run_actions(&shared, &mut session, &account, &folders, &reconnect)
					.await
					.unwrap());
				server.await.unwrap();
			}
			assert!(shared.store().actions("a").is_empty());
			let toasts = events
				.lock()
				.unwrap()
				.iter()
				.filter(|e| matches!(e, Event::Toast { .. }))
				.count();
			assert_eq!(toasts, if confirmed { 0 } else { 2 });
		}
	})
	.await
	.unwrap();
}

async fn listen() -> (Account, tokio::net::TcpListener) {
	let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
	let mut account = account();
	account.imap_host = "127.0.0.1".into();
	account.imap_port = listener.local_addr().unwrap().port();
	account.password = "pw".into();
	(account, listener)
}

async fn expect_command(io: &mut BufReader<tokio::net::TcpStream>, expected: &str) -> String {
	let mut line = String::new();
	assert_ne!(io.read_line(&mut line).await.unwrap(), 0, "waiting for {expected}");
	let (tag, command) = line.trim_end().split_once(' ').unwrap();
	assert_eq!(command, expected);
	tag.into()
}

async fn reply(io: &mut BufReader<tokio::net::TcpStream>, command: &str, response: &str) {
	let tag = expect_command(io, command).await;
	io.write_all(response.replace("@tag@", &tag).as_bytes()).await.unwrap();
}

#[tokio::test]
async fn raw_sent_fetch_searches_when_the_mailbox_or_current_uid_is_unverified() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		for (synced_mailbox, current_uid) in [(None, 20), (Some("Old Sent"), 20), (Some("Sent"), 22)] {
			let (account, listener) = listen().await;
			let (shared, _) = state(&account);
			let reference = ServerRef {
				uid: Some(20),
				uid_validity: Some(7),
				folder: SENT.into(),
				message_id: "m22@example.test".into(),
			};
			{
				let store = shared.store();
				if let Some(name) = synced_mailbox {
					store.sync_checkpoint("a", SENT, name, 7);
				}
				let cached = Parsed {
					message_id: reference.message_id.clone(),
					..Default::default()
				};
				store.insert("a", SENT, Some(current_uid), true, true, &cached);
			}
			let mut folders = action_folders(false);
			folders.sent = Some("Sent".into());
			shared.folders.lock().unwrap().insert("a".into(), folders);
			let server = async {
				let (socket, _) = listener.accept().await.unwrap();
				let mut io = BufReader::new(socket);
				io.write_all(b"* OK ready\r\n").await.unwrap();
				reply(&mut io, "LOGIN \"me\" \"pw\"", "@tag@ OK login\r\n").await;
				reply(
					&mut io,
					"SELECT \"Sent\"",
					"* 2 EXISTS\r\n* OK [UIDVALIDITY 7] selected\r\n@tag@ OK select\r\n",
				)
				.await;
				reply(
					&mut io,
					"UID SEARCH HEADER Message-ID \"<m22@example.test>\"",
					"* SEARCH 22\r\n@tag@ OK search\r\n",
				)
				.await;
				reply(&mut io, "UID FETCH 22 (UID BODY.PEEK[])", &body(22, false)).await;
				reply(&mut io, "LOGOUT", "@tag@ OK logout\r\n").await;
			};
			let (raw, ()) = tokio::join!(fetch_raw(&shared, &account, &reference), server);
			let parsed = mail_parse::parse(&raw.unwrap(), "unused").unwrap();
			assert_eq!(parsed.message_id, reference.message_id);
		}
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn sent_files_without_an_inbox_session_or_cached_folder() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		use tokio::io::AsyncReadExt;

		let (account, listener) = listen().await;
		let (shared, _) = state(&account);
		let raw = b"From: me@example.test\r\nTo: you@example.test\r\nSubject: Sent\r\nMessage-ID: <sent@example.test>\r\n\r\nhello";
		let out = crate::mail_store::Outgoing {
			id: 1,
			account: "a".into(),
			raw: raw.to_vec(),
			send_at: now(),
			remind_after: None,
			message_id: "sent@example.test".into(),
			recipients: vec!["you@example.test".into()],
		};
		let server = async {
			let (socket, _) = listener.accept().await.unwrap();
			let mut io = BufReader::new(socket);
			io.write_all(b"* OK ready\r\n").await.unwrap();
			reply(&mut io, "LOGIN \"me\" \"pw\"", "@tag@ OK login\r\n").await;
			reply(
				&mut io,
				"LIST \"\" \"*\"",
				"* LIST (\\Sent) \"/\" \"Custom Sent\"\r\n@tag@ OK listed\r\n",
			)
			.await;
			let tag = expect_command(&mut io, &format!("APPEND \"Custom Sent\" (\\Seen) {{{}}}", raw.len())).await;
			io.write_all(b"+ send literal\r\n").await.unwrap();
			let mut literal = vec![0; raw.len() + 2];
			io.read_exact(&mut literal).await.unwrap();
			assert_eq!(&literal[..raw.len()], raw);
			assert_eq!(&literal[raw.len()..], b"\r\n");
			io.write_all(format!("{tag} OK appended\r\n").as_bytes()).await.unwrap();
			reply(&mut io, "LOGOUT", "@tag@ OK logged out\r\n").await;
		};
		let message_id = out.message_id.clone();
		publish_sent(&shared, account, out);
		server.await;
		assert!(shared.store().thread_of("a", &message_id).is_some());
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn polling_reconciles_initially_and_on_change_but_not_on_an_unchanged_wake() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		for initial_ok in [false, true] {
			let (account, listener) = listen().await;
			let (shared, _) = state(&account);
			{
				let store = shared.store();
				store.sync_checkpoint("a", INBOX, INBOX_NAME, 7);
				store.advance_sync_checkpoint("a", INBOX, 7, 3);
				let mut parsed = mail_parse::parse(
					b"From: me@example.test\r\nSubject: Cached\r\n\r\nhello",
					"cached@example.test",
				)
				.unwrap();
				parsed.date = now();
				store.insert("a", INBOX, Some(1), false, true, &parsed);
			}
			let wake = Notify::new();
			let reconnect = Notify::new();
			let connected = Notify::new();
			let mut backoff = MAX_BACKOFF;
			let mut retry = DeliveryRetry::default();
			let server = async {
				let (socket, _) = listener.accept().await.unwrap();
				let mut io = BufReader::new(socket);
				io.write_all(b"* OK ready\r\n").await.unwrap();
				reply(&mut io, "LOGIN \"me\" \"pw\"", "@tag@ OK login\r\n").await;
				let select = "SELECT \"INBOX\"";
				let stable =
					"* 2 EXISTS\r\n* OK [UIDVALIDITY 7] stable\r\n* OK [UIDNEXT 3] next\r\n@tag@ OK selected\r\n";
				let fetch = "UID FETCH 1 (UID FLAGS)";
				let flags = "* 1 FETCH (UID 1 FLAGS (\\Seen))\r\n@tag@ OK flags\r\n";
				reply(&mut io, select, stable).await;
				let mut maintenance = flag_connection(&listener, stable).await;
				if initial_ok {
					reply(&mut maintenance, fetch, flags).await;
					while shared
						.store()
						.thread_row(&account.as_ref(), "cached@example.test", true)
						.unwrap()
						.unread
					{
						tokio::task::yield_now().await;
					}
					wake.notify_one();
					reply(&mut io, select, stable).await;
					tokio::select! {
						_ = listener.accept() => panic!("unchanged poll scheduled flag maintenance"),
						_ = tokio::time::sleep(Duration::from_millis(25)) => {}
					}
					wake.notify_one();
					reply(&mut io, select, &stable.replace("2 EXISTS", "1 EXISTS")).await;
					let mut maintenance = flag_connection(&listener, stable).await;
					reply(&mut maintenance, fetch, &flags.replace("\\Seen", "")).await;
					while !shared
						.store()
						.thread_row(&account.as_ref(), "cached@example.test", true)
						.unwrap()
						.unread
					{
						tokio::task::yield_now().await;
					}
				} else {
					expect_command(&mut maintenance, fetch).await;
					drop(maintenance);
					wake.notify_one();
					reply(&mut io, select, stable).await;
					assert!(
						shared
							.store()
							.thread_row(&account.as_ref(), "cached@example.test", true)
							.unwrap()
							.unread
					);
				}
				reconnect.notify_one();
			};
			let (result, ()) = tokio::join!(
				session_loop(
					&shared,
					&account,
					&wake,
					&reconnect,
					&connected,
					(&mut backoff, &mut retry),
					true
				),
				server,
			);
			assert!(matches!(result, Ok(SessionEnd::Reconnect)));
			assert_eq!(backoff, MIN_BACKOFF);
		}
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn rejected_returns_repair_only_uidless_inbox_rows_and_emit_changed() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		for (kind, source, mailbox) in [("restore", ARCHIVE, "Archive"), ("unspam", JUNK, "Junk")] {
			let account = account();
			let (shared, events) = state(&account);
			let insert = |message_id, folder, uid| {
				let p = Parsed {
					message_id,
					..Default::default()
				};
				shared.store().insert("a", folder, uid, false, false, &p).id
			};
			let optimistic = insert("optimistic@x".into(), INBOX, None);
			let synced = insert("synced@x".into(), INBOX, Some(9));
			let moved = insert("moved@x".into(), SENT, None);
			let refs = ["optimistic@x", "synced@x", "moved@x"].map(|id| ServerRef {
				folder: source.into(),
				..action_ref(id, Some(5))
			});
			shared.store().queue_action("a", kind, &refs);
			let (mut session, server) = script(vec![
				login(),
				step(
					&format!("SELECT \"{mailbox}\""),
					"* 1 EXISTS\r\n* OK [UIDVALIDITY 5] stable\r\n@tag@ OK selected\r\n",
				),
				step("UID MOVE 7 \"INBOX\"", "@tag@ NO not allowed\r\n"),
			])
			.await;
			assert!(
				!run_actions(&shared, &mut session, &account, &action_folders(true), &Notify::new())
					.await
					.unwrap()
			);
			server.await.unwrap();
			let store = shared.store();
			assert!(store.actions("a").is_empty());
			assert_eq!(store.message_by_id(optimistic).unwrap().1, source);
			assert_eq!(store.message_by_id(synced).unwrap().1, INBOX);
			assert_eq!(store.message_by_id(moved).unwrap().1, SENT);
			let events = events.lock().unwrap();
			assert!(events
				.iter()
				.any(|e| matches!(e, Event::Changed { accounts } if accounts == &["a"])));
			assert!(events.iter().any(|e| matches!(e, Event::Toast { .. })));
		}
	})
	.await
	.unwrap();
}

#[test]
fn rejected_return_does_not_undo_a_later_return_to_the_same_folder() {
	let store = Store::in_memory();
	let p = Parsed {
		message_id: "m@x".into(),
		..Default::default()
	};
	let row = store.insert("a", INBOX, None, false, false, &p).id;
	let from_archive = ServerRef {
		folder: ARCHIVE.into(),
		..action_ref("m@x", Some(5))
	};
	store.queue_action("a", "restore", std::slice::from_ref(&from_archive));
	store.queue_action("a", "archive", &[action_ref("m@x", Some(5))]);
	store.queue_action("a", "restore", &[from_archive]);
	let rejected = store.actions("a").remove(0);
	assert!(!store.reject_action("a", &rejected));
	assert_eq!(store.message_by_id(row).unwrap().1, INBOX);
	assert_eq!(
		store.actions("a").into_iter().map(|a| a.kind).collect::<Vec<_>>(),
		["archive", "restore"]
	);
}

#[tokio::test]
async fn copy_fallback_requires_uid_expunge_capability() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		for (capabilities, can_uid_expunge, can_move) in [
			("IMAP4rev1", false, false),
			("IMAP4rev1 UIDPLUS", true, false),
			("IMAP4rev1 IMAP4REV2", true, false),
			("IMAP4rev1 MOVE", false, true),
		] {
			let account = account();
			let (shared, events) = state(&account);
			shared
				.store()
				.queue_action("a", "archive", &[action_ref("m@x", Some(5))]);
			let mut commands = vec![
				login(),
				step(
					"LIST \"\" \"*\"",
					"* LIST (\\Archive) \"/\" \"Archive\"\r\n@tag@ OK listed\r\n",
				),
				step(
					"CAPABILITY",
					&format!("* CAPABILITY {capabilities}\r\n@tag@ OK capabilities\r\n"),
				),
			];
			if can_move || can_uid_expunge {
				commands.push(select_inbox(5));
				if can_move {
					commands.push(step("UID MOVE 7 \"Archive\"", "@tag@ OK moved\r\n"));
				} else {
					commands.extend([
						step("UID COPY 7 \"Archive\"", "@tag@ OK copied\r\n"),
						step("UID STORE 7 +FLAGS.SILENT (\\Deleted)", "@tag@ OK marked\r\n"),
						step("UID EXPUNGE 7", "@tag@ OK expunged\r\n"),
					]);
				}
			}
			let (mut session, server) = script(commands).await;
			let folders = folders(&mut session, &account).await.unwrap();
			assert_eq!(folders.can_uid_expunge, can_uid_expunge);
			assert_eq!(folders.can_move, can_move);
			assert!(!run_actions(&shared, &mut session, &account, &folders, &Notify::new())
				.await
				.unwrap());
			server.await.unwrap();
			assert!(shared.store().actions("a").is_empty());
			assert_eq!(
				events
					.lock()
					.unwrap()
					.iter()
					.any(|e| matches!(e, Event::Toast { text, .. } if text.contains("UID EXPUNGE"))),
				!can_move && !can_uid_expunge,
			);
		}
	})
	.await
	.unwrap();
}

async fn flag_connection(listener: &tokio::net::TcpListener, selected: &str) -> BufReader<tokio::net::TcpStream> {
	let (socket, _) = listener.accept().await.unwrap();
	let mut io = BufReader::new(socket);
	io.write_all(b"* OK ready\r\n").await.unwrap();
	reply(&mut io, "LOGIN \"me\" \"pw\"", "@tag@ OK login\r\n").await;
	reply(&mut io, "EXAMINE \"INBOX\"", selected).await;
	io
}

#[tokio::test]
async fn stalled_inbox_retry_keeps_idle_online_and_recovers_the_checkpoint() {
	stalled_inbox_retry_case(InboxStart::Synced).await;
}

#[tokio::test]
async fn deferred_initial_inbox_mail_does_not_notify_after_reconnect() {
	stalled_inbox_retry_case(InboxStart::Fresh).await;
	stalled_inbox_retry_case(InboxStart::FreshWithoutUidNext).await;
}

#[tokio::test]
async fn gatekeeper_distinguishes_stalled_history_from_new_mail_before_first_success() {
	for blocked in [false, true] {
		stalled_inbox_retry_case(InboxStart::Gatekeeper { blocked }).await;
	}
}

enum InboxStart {
	Synced,
	Fresh,
	FreshWithoutUidNext,
	Gatekeeper { blocked: bool },
}

async fn stalled_inbox_retry_case(start: InboxStart) {
	tokio::time::timeout(TEST_TIMEOUT, async {
		async fn finish_idle(io: &mut BufReader<tokio::net::TcpStream>, tag: &str) {
			let mut line = String::new();
			io.read_line(&mut line).await.unwrap();
			assert_eq!(line, "DONE\r\n");
			io.write_all(format!("{tag} OK done\r\n").as_bytes()).await.unwrap();
		}

		let (mut account, listener) = listen().await;
		let gatekeeper = matches!(start, InboxStart::Gatekeeper { .. });
		account.gatekeeper = gatekeeper;
		let (shared, events) = state(&account);
		if gatekeeper {
			let store = shared.store();
			let cached =
				mail_parse::parse(b"From: cached@example.test\r\nSubject: Cached\r\n\r\nbody", "cached").unwrap();
			store.insert("a", ARCHIVE, None, true, true, &cached);
			if matches!(start, InboxStart::Gatekeeper { blocked: true }) {
				store.set_gate("a", "alice@example.test", Some("blocked"));
			}
		}
		let fresh = !matches!(start, InboxStart::Synced);
		let without_next = matches!(start, InboxStart::FreshWithoutUidNext);
		if !fresh {
			let store = shared.store();
			store.set_meta("synced:a", "1");
			store.sync_checkpoint("a", INBOX, INBOX_NAME, 7);
			store.advance_sync_checkpoint("a", INBOX, 7, 20);
		}
		let initial_search = |has_next| {
			if fresh {
				let high = if has_next { 20 } else { u32::MAX };
				format!(
					"UID SEARCH UID 1:{high} SINCE {}",
					imap_date(now() - SYNC_DAYS * 86_400)
				)
			} else {
				"UID SEARCH UID 20:20".into()
			}
		};
		let select = "SELECT \"INBOX\"";
		let stable = "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] stable\r\n* OK [UIDNEXT 21] next\r\n@tag@ OK selected\r\n";
		let initial = if without_next {
			"* 1 EXISTS\r\n* OK [UIDVALIDITY 7] stable\r\n@tag@ OK selected\r\n"
		} else {
			stable
		};
		let arrived = "* 2 EXISTS\r\n* OK [UIDVALIDITY 7] stable\r\n* OK [UIDNEXT 22] next\r\n@tag@ OK selected\r\n";
		let size20 = "* 1 FETCH (UID 20 RFC822.SIZE 100)\r\n@tag@ OK size\r\n";
		let wake = Notify::new();
		let reconnect = Notify::new();
		let connected = Notify::new();
		let mut backoff = MAX_BACKOFF;
		let mut retry = DeliveryRetry::inbox();

		let server = async {
			let (socket, _) = listener.accept().await.unwrap();
			let mut io = BufReader::new(socket);
			io.write_all(b"* OK ready\r\n").await.unwrap();
			reply(&mut io, "LOGIN \"me\" \"pw\"", "@tag@ OK login\r\n").await;
			reply(&mut io, select, initial).await;
			reply(
				&mut io,
				&initial_search(!without_next),
				"* SEARCH 20\r\n@tag@ OK search\r\n",
			)
			.await;
			reply(&mut io, "UID FETCH 20 (UID RFC822.SIZE)", size20).await;
			expect_command(&mut io, "UID FETCH 20 (UID FLAGS BODY.PEEK[])").await;
		};
		let (lost, ()) = tokio::join!(
			session_loop(
				&shared,
				&account,
				&wake,
				&reconnect,
				&connected,
				(&mut backoff, &mut retry),
				false
			),
			server,
		);
		assert!(lost.is_err());
		if fresh {
			assert_eq!(shared.store().initial_inbox_upper("a", 7), Some(20));
		}

		async fn fetch_21(io: &mut BufReader<tokio::net::TcpStream>) {
			reply(
				io,
				"UID FETCH 21 (UID RFC822.SIZE)",
				"* 2 FETCH (UID 21 RFC822.SIZE 100)\r\n@tag@ OK size\r\n",
			)
			.await;
			reply(
				io,
				"UID FETCH 21 (UID FLAGS BODY.PEEK[])",
				&body_from(21, false, "new@example.test"),
			)
			.await;
		}

		let server = async {
			let (socket, _) = listener.accept().await.unwrap();
			let mut live = BufReader::new(socket);
			live.write_all(b"* OK ready\r\n").await.unwrap();
			reply(&mut live, "LOGIN \"me\" \"pw\"", "@tag@ OK login\r\n").await;
			if gatekeeper {
				// UID 21 arrived during the reconnect, before the first successful delivery pass.
				assert_eq!(
					shared.store().gate("a", "cached@example.test").as_deref(),
					Some("accepted")
				);
				assert!(shared.store().meta("synced:a").is_none());
				reply(&mut live, select, arrived).await;
				let query = format!("UID SEARCH UID 1:21 SINCE {}", imap_date(now() - SYNC_DAYS * 86_400));
				reply(&mut live, &query, "* SEARCH 20 21\r\n@tag@ OK search\r\n").await;
				fetch_21(&mut live).await;
			} else {
				reply(&mut live, select, stable).await;
				reply(&mut live, &initial_search(true), "* SEARCH 20\r\n@tag@ OK search\r\n").await;
			}
			let caps = expect_command(&mut live, "CAPABILITY").await;

			// CAPABILITY holds the maintenance branch off until the retry has its own connection.
			let mut isolated = flag_connection(&listener, stable).await;
			reply(&mut isolated, "UID FETCH 20 (UID RFC822.SIZE)", size20).await;
			let retry_tag = expect_command(&mut isolated, "UID FETCH 20 (UID FLAGS BODY.PEEK[])").await;
			let response = body(20, false);
			let (row, completion) = response.split_once("@tag@").unwrap();
			isolated.write_all(row.as_bytes()).await.unwrap();

			live.write_all(format!("* CAPABILITY IMAP4rev1 IDLE\r\n{caps} OK caps\r\n").as_bytes())
				.await
				.unwrap();
			if !gatekeeper {
				reply(&mut live, select, stable).await;
				let tag = expect_command(&mut live, "IDLE").await;
				live.write_all(b"+ idling\r\n* 2 EXISTS\r\n").await.unwrap();
				finish_idle(&mut live, &tag).await;
				reply(&mut live, select, arrived).await;
				reply(
					&mut live,
					"UID SEARCH UID 20:21",
					"* SEARCH 20 21\r\n@tag@ OK search\r\n",
				)
				.await;
				fetch_21(&mut live).await;
			}
			reply(&mut live, select, arrived).await;
			let tag = expect_command(&mut live, "IDLE").await;
			{
				let store = shared.store();
				assert_eq!(store.sync_uids("a", INBOX, 20, 21, None), [21]);
				assert_eq!(store.sync_checkpoint("a", INBOX, INBOX_NAME, 7).0, Some(20));
				assert_eq!(store.meta("synced:a").as_deref(), Some("1"));
				assert_eq!(store.initial_inbox_pending("a"), fresh);
			}
			assert!(events
				.lock()
				.unwrap()
				.iter()
				.any(|e| matches!(e, Event::Status { state: "online", .. })));

			live.write_all(b"+ idling\r\n").await.unwrap();
			isolated
				.write_all(format!("{retry_tag}{completion}").as_bytes())
				.await
				.unwrap();
			finish_idle(&mut live, &tag).await;
			if matches!(start, InboxStart::Gatekeeper { blocked: true }) {
				// The recovery wake follows publication and triage.
				reconnect.notify_one();
				return;
			}
			reply(&mut live, select, arrived).await;
			reply(
				&mut live,
				"UID SEARCH UID 20:21",
				"* SEARCH 20 21\r\n@tag@ OK search\r\n",
			)
			.await;
			reply(&mut live, select, arrived).await;
			expect_command(&mut live, "IDLE").await;
			let store = shared.store();
			assert_eq!(store.sync_uids("a", INBOX, 20, 21, None), [20, 21]);
			assert_eq!(store.sync_checkpoint("a", INBOX, INBOX_NAME, 7).0, Some(22));
			assert!(!store.initial_inbox_pending("a"));
			reconnect.notify_one();
		};
		let (result, ()) = tokio::join!(
			session_loop(
				&shared,
				&account,
				&wake,
				&reconnect,
				&connected,
				(&mut backoff, &mut retry),
				false
			),
			server,
		);
		assert!(matches!(result, Ok(SessionEnd::Reconnect)));
		assert_eq!(backoff, MIN_BACKOFF);
		if matches!(start, InboxStart::Gatekeeper { blocked: true }) {
			let (mut session, server) = script(vec![
				login(),
				select_inbox(7),
				step("UID STORE 20 +FLAGS.SILENT (\\Seen)", "@tag@ OK seen\r\n"),
				select_inbox(7),
				step("UID MOVE 20 \"Archive\"", "@tag@ OK moved\r\n"),
			])
			.await;
			assert!(
				!run_actions(&shared, &mut session, &account, &action_folders(true), &Notify::new())
					.await
					.unwrap()
			);
			server.await.unwrap();
			let store = shared.store();
			assert_eq!(store.refs("a", "m20@example.test")[0].folder, ARCHIVE);
			assert!(store.actions("a").is_empty());
		}
		let events = events.lock().unwrap();
		let notified: Vec<_> = events
			.iter()
			.filter_map(|event| match event {
				Event::Notify { subject, .. } => Some(subject.as_str()),
				_ => None,
			})
			.collect();
		if let InboxStart::Gatekeeper { blocked } = start {
			assert!(notified.is_empty());
			let store = shared.store();
			let expected = if blocked { "blocked" } else { "accepted" };
			assert_eq!(store.gate("a", "alice@example.test").as_deref(), Some(expected));
			assert!(store.gate("a", "new@example.test").is_none());
			let inbox = store.inbox(&[account.as_ref()], now());
			let [new] = inbox.new_senders.as_slice() else {
				panic!("expected exactly one screened sender");
			};
			assert_eq!(new.from_addr, "new@example.test");
		} else if fresh {
			assert_eq!(notified, ["Message 21"]);
		} else {
			assert_eq!(notified, ["Message 21", "Message 20"]);
		}
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn uidvalidity_reset_restarts_only_unfinished_initial_imports() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		for stalled in [false, true] {
			for has_uidnext in [false, true] {
				for gatekeeper in [false, true] {
					let mut account = account();
					account.gatekeeper = gatekeeper;
					let (shared, events) = state(&account);
					let mut retry = DeliveryRetry::inbox();
					if stalled {
						retry.select(INBOX_NAME, 7);
						retry.lost(&[20]);
					}

					for (validity, uid, sender) in [(7, 20, "old@example.test"), (8, 30, "reset@example.test")] {
						let uid_next = has_uidnext.then_some(uid + 1);
						let upper = uid_next.map_or(u32::MAX, |next| next - 1);
						let since = imap_date(now() - SYNC_DAYS * 86_400);
						let mut steps = vec![
							login(),
							step(
								&format!("UID SEARCH UID 1:{upper} SINCE {since}"),
								&format!("* SEARCH {uid}\r\n@tag@ OK search\r\n"),
							),
						];
						let offloaded = stalled && validity == 7;
						if !offloaded {
							steps.extend([
								step(
									&format!("UID FETCH {uid} (UID RFC822.SIZE)"),
									&format!("* 1 FETCH (UID {uid} RFC822.SIZE 100)\r\n@tag@ OK size\r\n"),
								),
								step(
									&format!("UID FETCH {uid} (UID FLAGS BODY.PEEK[])"),
									&body_from(uid, false, sender),
								),
							]);
						}
						let (mut session, server) = script(steps).await;
						let mailbox = async_imap::types::Mailbox {
							uid_validity: Some(validity),
							uid_next,
							..Default::default()
						};
						assert_eq!(
							sync_new(
								&shared,
								&mut session,
								&account,
								(INBOX, INBOX_NAME),
								&mailbox,
								&mut false,
								&mut retry
							)
							.await
							.unwrap(),
							!offloaded,
						);
						server.await.unwrap();

						let store = shared.store();
						assert_eq!(store.initial_inbox_pending("a"), offloaded);
						if validity == 7 {
							assert_eq!(store.initial_inbox_upper("a", 7), Some(20));
							if stalled {
								assert_eq!(retry.candidate(), Some((7, 20)));
								assert_eq!(store.message_uid("a", INBOX, "m20@example.test"), None);
							}
							// Delivery can go online while the historical UID is offloaded.
							store.set_meta("synced:a", "1");
						} else {
							assert_eq!(store.initial_inbox_upper("a", 8), stalled.then_some(30));
							if gatekeeper {
								assert_eq!(store.gate("a", sender).as_deref(), stalled.then_some("accepted"));
							}
						}
					}

					let events = events.lock().unwrap();
					let subjects: Vec<_> = events
						.iter()
						.filter_map(|event| match event {
							Event::Notify { subject, .. } => Some(subject.as_str()),
							_ => None,
						})
						.collect();
					let expected: &[&str] = if stalled || gatekeeper { &[] } else { &["Message 30"] };
					assert_eq!(subjects, expected);
				}
			}
		}
	})
	.await
	.unwrap();
}

#[test]
fn late_sent_delivery_accepts_correspondents_without_overriding_a_block() {
	for gatekeeper in [true, false] {
		let mut account = account();
		account.gatekeeper = gatekeeper;
		let (shared, _) = state(&account);
		{
			let store = shared.store();
			store.set_meta("gk:a", "1");
			store.sync_checkpoint("a", SENT, "Sent", 7);
			store.set_gate("a", "blocked@example.test", Some("blocked"));
		}
		let parsed = mail_parse::parse(
			b"From: me@example.test\r\nTo: known@example.test\r\nCc: blocked@example.test\r\nSubject: Sent\r\n\r\nbody",
			"sent-message",
		)
		.unwrap();
		assert_eq!(
			publish_group(
				&shared,
				&account,
				DeliveryPublication {
					selected: SelectedMailbox {
						folder: SENT,
						server: "Sent",
						validity: 7
					},
					retry: None,
				},
				true,
				vec![(1, true, parsed)],
			),
			(None, true),
		);
		let store = shared.store();
		assert_eq!(
			store.gate("a", "known@example.test").as_deref(),
			gatekeeper.then_some("accepted")
		);
		assert_eq!(store.gate("a", "blocked@example.test").as_deref(), Some("blocked"));
	}
}

#[tokio::test]
async fn server_search_discovers_historical_gatekeeper_senders_before_delivery_recovers() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		for snapshot_known in [true, false] {
			let (mut account, listener) = listen().await;
			account.gatekeeper = true;
			let (shared, _) = state(&account);
			let mut folders = action_folders(false);
			folders.sent = Some("Sent".into());
			shared.folders.lock().unwrap().insert("a".into(), folders);
			{
				let store = shared.store();
				store.sync_checkpoint("a", INBOX, INBOX_NAME, 7);
				store.sync_checkpoint("a", SENT, "Sent", 7);
				if snapshot_known {
					store.remember_initial_inbox("a", 7, 21, account.gatekeeper);
				}
				store.set_gate("a", "screened@example.test", None);
			}

			let server = async {
				let (socket, _) = listener.accept().await.unwrap();
				let mut io = BufReader::new(socket);
				io.write_all(b"* OK ready\r\n").await.unwrap();
				reply(&mut io, "LOGIN \"me\" \"pw\"", "@tag@ OK login\r\n").await;
				let historical = body(20, false);
				let screened = body_from(21, false, "screened@example.test");
				let mut inbox = String::new();
				if snapshot_known {
					inbox.push_str(body_from(22, false, "new@example.test").split_once("@tag@").unwrap().0);
				}
				inbox.push_str(screened.split_once("@tag@").unwrap().0);
				inbox.push_str(&historical);
				for (folder, count, search, uids, body) in [
					("Archive", 1, "10", "10", body_from(10, false, "archive@example.test")),
					(
						INBOX_NAME,
						if snapshot_known { 3 } else { 2 },
						if snapshot_known { "20 21 22" } else { "20 21" },
						if snapshot_known { "22,21,20" } else { "21,20" },
						inbox,
					),
					("Sent", 1, "30", "30", body_from(30, false, "sent@example.test")),
				] {
					reply(
						&mut io,
						&format!("SELECT \"{folder}\""),
						&format!("* {count} EXISTS\r\n* OK [UIDVALIDITY 7] selected\r\n@tag@ OK select\r\n"),
					)
					.await;
					reply(
						&mut io,
						"UID SEARCH ALL",
						&format!("* SEARCH {search}\r\n@tag@ OK search\r\n"),
					)
					.await;
					reply(&mut io, &format!("UID FETCH {uids} (UID FLAGS BODY.PEEK[])"), &body).await;
				}
				reply(&mut io, "LOGOUT", "@tag@ OK logout\r\n").await;
			};
			let query = crate::mail_store::SearchQuery::default();
			let (result, ()) = tokio::join!(server_search(&shared, &account, &query), server);
			result.unwrap();
			{
				let store = shared.store();
				assert_eq!(
					store.gate("a", "alice@example.test").as_deref(),
					snapshot_known.then_some("accepted")
				);
				assert_eq!(store.gate("a", "sent@example.test").as_deref(), Some("accepted"));
				for addr in ["archive@example.test", "new@example.test", "screened@example.test"] {
					assert_eq!(store.gate("a", addr), None, "{addr}");
				}
				assert!(store.thread_of("a", "m20@example.test").is_some());
				assert_eq!(store.message_uid("a", INBOX, "m20@example.test"), Some(20));
			}

			if !snapshot_known {
				let query = format!(
					"UID SEARCH UID 1:{} SINCE {}",
					u32::MAX,
					imap_date(now() - SYNC_DAYS * 86_400)
				);
				let (mut session, server) =
					script(vec![login(), step(&query, "* SEARCH 20 21\r\n@tag@ OK search\r\n")]).await;
				let mailbox = async_imap::types::Mailbox {
					uid_validity: Some(7),
					..Default::default()
				};
				assert!(!sync_new(
					&shared,
					&mut session,
					&account,
					(INBOX, INBOX_NAME),
					&mailbox,
					&mut false,
					&mut DeliveryRetry::inbox(),
				)
				.await
				.unwrap());
				server.await.unwrap();
				let store = shared.store();
				assert_eq!(store.gate("a", "alice@example.test").as_deref(), Some("accepted"));
				assert_eq!(store.gate("a", "screened@example.test"), None);
				assert_eq!(store.message_uid("a", INBOX, "m20@example.test"), Some(20));
			}
		}
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn delayed_server_search_refreshes_inbox_before_its_search_reply() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let (mut account, listener) = listen().await;
		account.gatekeeper = true;
		let (shared, events) = state(&account);
		let shared = Arc::new(shared);
		shared.folders.lock().unwrap().insert("a".into(), action_folders(true));
		{
			let store = shared.store();
			store.sync_checkpoint("a", INBOX, INBOX_NAME, 7);
			store.remember_initial_inbox("a", 7, 20, true);
			let cached = mail_parse::parse(
				b"From: alice@example.test\r\nSubject: Message 20\r\n\r\nhello\r\n",
				"m20@example.test",
			)
			.unwrap();
			store.insert("a", INBOX, Some(20), false, true, &cached);
			assert_eq!(store.inbox(&[account.as_ref()], now()).new_senders.len(), 1);
		}

		let server = async {
			let (socket, _) = listener.accept().await.unwrap();
			let mut io = BufReader::new(socket);
			io.write_all(b"* OK ready\r\n").await.unwrap();
			reply(&mut io, "LOGIN \"me\" \"pw\"", "@tag@ OK login\r\n").await;
			reply(&mut io, "SELECT \"Archive\"", "* 0 EXISTS\r\n@tag@ OK selected\r\n").await;
			reply(&mut io, "UID SEARCH TEXT \"hello\"", "* SEARCH\r\n@tag@ OK search\r\n").await;
			reply(
				&mut io,
				"SELECT \"INBOX\"",
				"* 1 EXISTS\r\n* OK [UIDVALIDITY 7] selected\r\n@tag@ OK select\r\n",
			)
			.await;
			reply(
				&mut io,
				"UID SEARCH TEXT \"hello\"",
				"* SEARCH 20\r\n@tag@ OK search\r\n",
			)
			.await;
			let fetch = expect_command(&mut io, "UID FETCH 20 (UID FLAGS BODY.PEEK[])").await;

			// The inbox can reopen while the server search is still pending.
			page(&shared, "work".into(), vec!["a".into()], PageRequest::Inbox).await;
			io.write_all(body(20, false).replace("@tag@", &fetch).as_bytes())
				.await
				.unwrap();
			let logout = expect_command(&mut io, "LOGOUT").await;
			{
				let events = events.lock().unwrap();
				assert_eq!(
					events
						.iter()
						.filter(|event| matches!(event, Event::ToPage { script, .. } if script.contains(".search(")))
						.count(),
					1,
					"only the initial search reply should exist before LOGOUT",
				);
				assert!(events
					.iter()
					.any(|event| matches!(event, Event::Changed { accounts } if accounts == &["a"])));
			}
			let view = shared.store().inbox(&[account.as_ref()], now());
			assert!(view.new_senders.is_empty());
			assert_eq!(view.important.len(), 1);
			io.write_all(format!("{logout} OK logout\r\n").as_bytes())
				.await
				.unwrap();
		};
		tokio::join!(
			page(
				&shared,
				"work".into(),
				vec!["a".into()],
				PageRequest::Search {
					query: "hello".into(),
					id: None,
					server: true,
				}
			),
			server,
		);
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn server_search_during_initial_delivery_search_cannot_raise_the_cutoff() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let (mut account, listener) = listen().await;
		account.gatekeeper = true;
		let (shared, _) = state(&account);
		shared.folders.lock().unwrap().insert("a".into(), action_folders(true));
		let query = format!(
			"UID SEARCH UID 1:{} SINCE {}",
			u32::MAX,
			imap_date(now() - SYNC_DAYS * 86_400)
		);
		let server = async {
			let (socket, _) = listener.accept().await.unwrap();
			let mut delivery = BufReader::new(socket);
			delivery.write_all(b"* OK ready\r\n").await.unwrap();
			reply(&mut delivery, "LOGIN \"me\" \"pw\"", "@tag@ OK login\r\n").await;
			let tag = expect_command(&mut delivery, &query).await;

			// Keep the empty delivery snapshot pending until a separate search caches UID 21.
			let search_server = async {
				let (socket, _) = listener.accept().await.unwrap();
				let mut io = BufReader::new(socket);
				io.write_all(b"* OK ready\r\n").await.unwrap();
				reply(&mut io, "LOGIN \"me\" \"pw\"", "@tag@ OK login\r\n").await;
				reply(&mut io, "SELECT \"Archive\"", "* 0 EXISTS\r\n@tag@ OK selected\r\n").await;
				reply(&mut io, "UID SEARCH ALL", "* SEARCH\r\n@tag@ OK search\r\n").await;
				reply(
					&mut io,
					"SELECT \"INBOX\"",
					"* 1 EXISTS\r\n* OK [UIDVALIDITY 7] selected\r\n@tag@ OK select\r\n",
				)
				.await;
				reply(&mut io, "UID SEARCH ALL", "* SEARCH 21\r\n@tag@ OK search\r\n").await;
				reply(
					&mut io,
					"UID FETCH 21 (UID FLAGS BODY.PEEK[])",
					&body_from(21, false, "new@example.test"),
				)
				.await;
				reply(&mut io, "LOGOUT", "@tag@ OK logout\r\n").await;
			};
			let search = crate::mail_store::SearchQuery::default();
			let (result, ()) = tokio::join!(server_search(&shared, &account, &search), search_server);
			result.unwrap();
			assert_eq!(shared.store().inbox_search_upper("a", 7), Some(21));
			delivery
				.write_all(format!("* SEARCH\r\n{tag} OK empty Inbox\r\n").as_bytes())
				.await
				.unwrap();

			reply(&mut delivery, &query, "* SEARCH 20 21\r\n@tag@ OK search\r\n").await;
			reply(
				&mut delivery,
				"UID FETCH 20 (UID RFC822.SIZE)",
				"* 1 FETCH (UID 20 RFC822.SIZE 100)\r\n@tag@ OK size\r\n",
			)
			.await;
			reply(&mut delivery, "UID FETCH 20 (UID FLAGS BODY.PEEK[])", &body(20, false)).await;
		};
		let deliver = async {
			let mut session = connect(&account).await.unwrap();
			let mailbox = async_imap::types::Mailbox {
				uid_validity: Some(7),
				..Default::default()
			};
			let mut retry = DeliveryRetry::inbox();
			for expected_delivery in [false, true] {
				assert_eq!(
					sync_new(
						&shared,
						&mut session,
						&account,
						(INBOX, INBOX_NAME),
						&mailbox,
						&mut false,
						&mut retry
					)
					.await
					.unwrap(),
					expected_delivery,
				);
				assert_eq!(shared.store().initial_inbox_upper("a", 7), Some(0));
			}
		};
		tokio::join!(deliver, server);
		let store = shared.store();
		assert_eq!(store.message_uid("a", INBOX, "m20@example.test"), Some(20));
		assert_eq!(store.gate("a", "alice@example.test"), None);
		assert_eq!(store.gate("a", "new@example.test"), None);
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn initial_inbox_backfill_emits_changed_before_fetch_completes() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let (mut account, listener) = listen().await;
		account.gatekeeper = true;
		let (shared, events) = state(&account);
		{
			let store = shared.store();
			store.sync_checkpoint("a", INBOX, INBOX_NAME, 7);
			store.remember_inbox_search_sender("a", 7, 20, "alice@example.test");
		}
		let query = format!(
			"UID SEARCH UID 1:{} SINCE {}",
			u32::MAX,
			imap_date(now() - SYNC_DAYS * 86_400)
		);
		let server = async {
			let (socket, _) = listener.accept().await.unwrap();
			let mut io = BufReader::new(socket);
			io.write_all(b"* OK ready\r\n").await.unwrap();
			reply(&mut io, "LOGIN \"me\" \"pw\"", "@tag@ OK login\r\n").await;
			reply(&mut io, &query, "* SEARCH 21\r\n@tag@ OK search\r\n").await;
			expect_command(&mut io, "UID FETCH 21 (UID RFC822.SIZE)").await;
			assert_eq!(
				shared.store().gate("a", "alice@example.test").as_deref(),
				Some("accepted")
			);
			assert!(events
				.lock()
				.unwrap()
				.iter()
				.any(|e| matches!(e, Event::Changed { accounts } if accounts == &["a"])));
			// Disconnect without a FETCH reply: the publication event already happened.
		};
		let deliver = async {
			let mut session = connect(&account).await.unwrap();
			let mailbox = async_imap::types::Mailbox {
				uid_validity: Some(7),
				..Default::default()
			};
			assert!(sync_new(
				&shared,
				&mut session,
				&account,
				(INBOX, INBOX_NAME),
				&mailbox,
				&mut false,
				&mut DeliveryRetry::inbox()
			)
			.await
			.is_err());
		};
		tokio::join!(deliver, server);
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn done_moves_a_synthetic_inbox_search_hit_before_the_first_snapshot() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let (mut account, listener) = listen().await;
		account.gatekeeper = true;
		let (shared, events) = state(&account);
		let folders = action_folders(true);
		shared.folders.lock().unwrap().insert("a".into(), folders.clone());
		{
			let store = shared.store();
			store.sync_checkpoint("a", INBOX, INBOX_NAME, 7);
			store.set_meta("gk:a", "1");
		}

		let server = async {
			let (socket, _) = listener.accept().await.unwrap();
			let mut io = BufReader::new(socket);
			io.write_all(b"* OK ready\r\n").await.unwrap();
			reply(&mut io, "LOGIN \"me\" \"pw\"", "@tag@ OK login\r\n").await;
			reply(&mut io, "SELECT \"Archive\"", "* 0 EXISTS\r\n@tag@ OK selected\r\n").await;
			reply(&mut io, "UID SEARCH ALL", "* SEARCH\r\n@tag@ OK search\r\n").await;
			reply(
				&mut io,
				"SELECT \"INBOX\"",
				"* 1 EXISTS\r\n* OK [UIDVALIDITY 7] selected\r\n@tag@ OK select\r\n",
			)
			.await;
			reply(&mut io, "UID SEARCH ALL", "* SEARCH 20\r\n@tag@ OK search\r\n").await;
			let raw = "From: alice@example.test\r\nSubject: No Message-ID\r\n\r\nbody\r\n";
			reply(
				&mut io,
				"UID FETCH 20 (UID FLAGS BODY.PEEK[])",
				&format!(
					"* 1 FETCH (UID 20 FLAGS () BODY[] {{{}}}\r\n{raw})\r\n@tag@ OK fetch\r\n",
					raw.len()
				),
			)
			.await;
			reply(&mut io, "LOGOUT", "@tag@ OK logout\r\n").await;
		};
		let query = crate::mail_store::SearchQuery::default();
		let (result, ()) = tokio::join!(server_search(&shared, &account, &query), server);
		result.unwrap();
		let thread = "20.7.inbox@a";
		assert_eq!(shared.store().initial_inbox_upper("a", 7), None);
		act(
			&shared,
			String::new(),
			Verb::Done,
			&[Item {
				account: "a".into(),
				thread: thread.into(),
			}],
			None,
		);
		{
			let store = shared.store();
			let actions = store.actions("a");
			assert_eq!(actions[0].refs[0].uid, Some(20));
			assert_eq!(actions[0].refs[0].uid_validity, Some(7));
		}
		// Delivery can still see the search hit while Done is queued locally.
		let selected = SelectedMailbox {
			folder: INBOX,
			server: INBOX_NAME,
			validity: 7,
		};
		let parsed = mail_parse::parse(
			b"From: alice@example.test\r\nSubject: No Message-ID\r\n\r\nbody\r\n",
			thread,
		)
		.unwrap();
		assert_eq!(
			publish_group(
				&shared,
				&account,
				DeliveryPublication { selected, retry: None },
				true,
				vec![(20, false, parsed)],
			),
			(Some(20), false),
		);
		let (mut session, server) = script(vec![
			login(),
			select_inbox(7),
			step("UID MOVE 20 \"Archive\"", "@tag@ OK moved\r\n"),
		])
		.await;
		assert!(!run_actions(&shared, &mut session, &account, &folders, &Notify::new())
			.await
			.unwrap());
		server.await.unwrap();
		{
			let store = shared.store();
			assert!(store.actions("a").is_empty());
			assert_eq!(store.refs("a", thread)[0].folder, ARCHIVE);
			assert_eq!(store.gate("a", "alice@example.test"), None);
		}
		let query = format!(
			"UID SEARCH UID 1:{} SINCE {}",
			u32::MAX,
			imap_date(now() - SYNC_DAYS * 86_400)
		);
		let mailbox = async_imap::types::Mailbox {
			uid_validity: Some(7),
			..Default::default()
		};
		let (mut session, server) = script(vec![
			login(),
			step(&query, "* SEARCH\r\n@tag@ OK empty Inbox\r\n"),
			step(&query, "* SEARCH 21\r\n@tag@ OK new mail\r\n"),
			step(
				"UID FETCH 21 (UID RFC822.SIZE)",
				"* 1 FETCH (UID 21 RFC822.SIZE 100)\r\n@tag@ OK size\r\n",
			),
			("UID FETCH 21 (UID FLAGS BODY.PEEK[])".into(), body(21, false)),
		])
		.await;
		let mut retry = DeliveryRetry::inbox();
		for expected_delivery in [false, true] {
			assert_eq!(
				sync_new(
					&shared,
					&mut session,
					&account,
					(INBOX, INBOX_NAME),
					&mailbox,
					&mut false,
					&mut retry
				)
				.await
				.unwrap(),
				expected_delivery,
			);
			let store = shared.store();
			assert_eq!(store.initial_inbox_upper("a", 7), Some(20));
			assert_eq!(store.gate("a", "alice@example.test").as_deref(), Some("accepted"));
			store.set_meta("synced:a", "1");
		}
		server.await.unwrap();
		let events = events.lock().unwrap();
		let notifications: Vec<_> = events
			.iter()
			.filter_map(|event| match event {
				Event::Notify { subject, .. } => Some(subject.as_str()),
				_ => None,
			})
			.collect();
		assert_eq!(notifications, ["Message 21"]);
	})
	.await
	.unwrap();
}

#[test]
fn gatekeeper_undo_survives_sent_and_historical_inbox_refetch() {
	let mut account = account();
	account.gatekeeper = true;
	let (shared, _) = state(&account);
	let addr = "alice@example.test";
	let inbox = mail_parse::parse(
		b"From: alice@example.test\r\nSubject: Inbox\r\n\r\nbody",
		"inbox-message",
	)
	.unwrap();
	let sent = mail_parse::parse(
		b"From: me@example.test\r\nTo: alice@example.test\r\nCc: discovered@example.test\r\nSubject: Sent\r\n\r\nbody",
		"sent-message",
	)
	.unwrap();

	{
		let store = shared.store();
		store.sync_checkpoint("a", INBOX, INBOX_NAME, 7);
		store.sync_checkpoint("a", SENT, "Sent", 7);
		store.remember_initial_inbox("a", 7, 20, false);
		store.set_meta("synced:a", "1");
		store.insert("a", INBOX, Some(20), false, true, &inbox);
		store.insert("a", SENT, Some(1), true, true, &sent);
		// A sender row with no explicit decision still permits discovery.
		store.set_sender_class("a", "discovered@example.test", Some("other"));

		store.set_gate("a", addr, Some("accepted"));
		assert!(store.inbox(&[account.as_ref()], now()).new_senders.is_empty());
		store.set_gate("a", addr, None);
	}

	for (folder, server, uid, seen, parsed) in [(SENT, "Sent", 1, true, sent), (INBOX, INBOX_NAME, 20, false, inbox)] {
		assert_eq!(
			publish_group(
				&shared,
				&account,
				DeliveryPublication {
					selected: SelectedMailbox {
						folder,
						server,
						validity: 7
					},
					retry: None,
				},
				true,
				vec![(uid, seen, parsed)],
			),
			(None, true),
		);
		let store = shared.store();
		assert_eq!(store.gate("a", addr), None);
		let view = store.inbox(&[account.as_ref()], now());
		assert_eq!(view.new_senders.len(), 1);
		assert_eq!(view.new_senders[0].from_addr, addr);
	}

	let store = shared.store();
	assert_eq!(store.gate("a", "discovered@example.test").as_deref(), Some("accepted"));
	store.set_gate("a", addr, Some("accepted"));
	assert_eq!(store.gate("a", addr).as_deref(), Some("accepted"));
	assert!(store.inbox(&[account.as_ref()], now()).new_senders.is_empty());
}

#[tokio::test]
async fn inbox_retry_does_not_overwrite_actions_on_its_message() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		for kind in ["seen", "archive", "refresh_flags"] {
			let (account, listener) = listen().await;
			let (shared, events) = state(&account);
			shared.store().set_meta("synced:a", "1");
			shared.store().sync_checkpoint("a", INBOX, INBOX_NAME, 7);
			shared.store().advance_sync_checkpoint("a", INBOX, 7, 20);
			let id = "m20@example.test";
			if kind == "refresh_flags" {
				let store = shared.store();
				// The prior UID is cached; UID 20 itself is still eligible for retry.
				let cached = Parsed {
					message_id: id.into(),
					..Default::default()
				};
				store.insert("a", INBOX, Some(19), true, false, &cached);
				store.queue_action("a", kind, &store.inbox_refs("a", id));
			}
			let server = async {
				let mut io = flag_connection(
					&listener,
					"* 1 EXISTS\r\n* OK [UIDVALIDITY 7] selected\r\n@tag@ OK examine\r\n",
				)
				.await;
				reply(
					&mut io,
					"UID FETCH 20 (UID RFC822.SIZE)",
					"* 1 FETCH (UID 20 RFC822.SIZE 100)\r\n@tag@ OK size\r\n",
				)
				.await;
				let tag = expect_command(&mut io, "UID FETCH 20 (UID FLAGS BODY.PEEK[])").await;
				let response = body(20, false);
				let (row, completion) = response.split_once("@tag@").unwrap();
				io.write_all(row.as_bytes()).await.unwrap();
				{
					let store = shared.store();
					if kind != "refresh_flags" {
						// Search cached this message after the retry started.
						let cached = Parsed {
							message_id: id.into(),
							..Default::default()
						};
						store.insert("a", INBOX, Some(20), false, false, &cached);
						store.queue_action("a", kind, &store.inbox_refs("a", id));
						if kind == "seen" {
							store.set_seen("a", &[id.into()], true);
						} else {
							store.move_local("a", &[id.into()], ARCHIVE);
						}
					}
					// Neither the seeded refresh nor the new action is pending at publication.
					store.action_done("a", store.actions("a")[0].id);
				}
				io.write_all(format!("{tag}{completion}").as_bytes()).await.unwrap();
			};
			let (result, ()) = tokio::join!(
				retry_inbox_uid(&shared, &account, InboxRetryUid { validity: 7, uid: 20 }),
				server
			);
			assert!(!result.unwrap());
			let store = shared.store();
			assert!(store.actions("a").is_empty());
			assert_eq!(store.sync_checkpoint("a", INBOX, INBOX_NAME, 7).0, Some(20));
			let thread = store.thread("a", id);
			if kind == "archive" {
				assert_eq!(thread[0].folder, ARCHIVE);
			} else {
				assert!(thread[0].seen);
			}
			if kind == "refresh_flags" {
				assert_eq!(store.message_uid("a", INBOX, id), Some(19));
			}
			assert!(!thread[0].body_loaded);
			assert!(events.lock().unwrap().is_empty());
		}
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn inbox_retry_does_not_overwrite_remote_read_or_archive_after_search_caches_uid() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		for archived in [false, true] {
			let (account, listener) = listen().await;
			let (shared, _) = state(&account);
			let selected = SelectedMailbox {
				folder: INBOX,
				server: INBOX_NAME,
				validity: 7,
			};
			shared.store().sync_checkpoint("a", INBOX, INBOX_NAME, 7);
			shared.folders.lock().unwrap().insert("a".into(), action_folders(true));
			let server = async {
				let examined = "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] stable\r\n@tag@ OK examine\r\n";
				let mut retry = flag_connection(&listener, examined).await;
				reply(
					&mut retry,
					"UID FETCH 20 (UID RFC822.SIZE)",
					"* 1 FETCH (UID 20 RFC822.SIZE 100)\r\n@tag@ OK size\r\n",
				)
				.await;
				let tag = expect_command(&mut retry, "UID FETCH 20 (UID FLAGS BODY.PEEK[])").await;

				let search_server = async {
					let (socket, _) = listener.accept().await.unwrap();
					let mut io = BufReader::new(socket);
					io.write_all(b"* OK ready\r\n").await.unwrap();
					reply(&mut io, "LOGIN \"me\" \"pw\"", "@tag@ OK login\r\n").await;
					reply(&mut io, "SELECT \"Archive\"", "* 0 EXISTS\r\n@tag@ OK selected\r\n").await;
					reply(&mut io, "UID SEARCH ALL", "* SEARCH\r\n@tag@ OK search\r\n").await;
					reply(
						&mut io,
						"SELECT \"INBOX\"",
						"* 1 EXISTS\r\n* OK [UIDVALIDITY 7] stable\r\n@tag@ OK select\r\n",
					)
					.await;
					reply(&mut io, "UID SEARCH ALL", "* SEARCH 20\r\n@tag@ OK search\r\n").await;
					let date = imap_date(now()).replace('-', " ");
					let raw = format!(
						"From: alice@example.test\r\nDate: {date} 00:00:00 +0000\r\n\
						 Message-ID: <m20@example.test>\r\nSubject: Cached by search\r\n\r\nbody\r\n"
					);
					let response = format!(
						"* 1 FETCH (UID 20 FLAGS () BODY[] {{{}}}\r\n{raw})\r\n@tag@ OK fetch\r\n",
						raw.len()
					);
					reply(&mut io, "UID FETCH 20 (UID FLAGS BODY.PEEK[])", &response).await;
					reply(&mut io, "LOGOUT", "@tag@ OK logout\r\n").await;
				};
				let search = crate::mail_store::SearchQuery::default();
				let (result, ()) = tokio::join!(server_search(&shared, &account, &search), search_server);
				result.unwrap();
				assert_eq!(shared.store().message_uid("a", INBOX, "m20@example.test"), Some(20));

				let mut steps = vec![login()];
				if archived {
					steps.push(step("UID FETCH 20 (UID FLAGS)", "@tag@ OK flags\r\n"));
					steps.push(step("UID SEARCH UID 20", "* SEARCH\r\n@tag@ OK gone\r\n"));
				} else {
					steps.push(step(
						"UID FETCH 20 (UID FLAGS)",
						"* 1 FETCH (UID 20 FLAGS (\\Seen))\r\n@tag@ OK flags\r\n",
					));
				}
				let (mut maintenance, maintenance_server) = script(steps).await;
				assert!(reconcile_flags(&shared, &mut maintenance, "a", selected).await.unwrap());
				maintenance_server.await.unwrap();
				retry
					.write_all(body(20, false).replace("@tag@", &tag).as_bytes())
					.await
					.unwrap();
			};
			let (result, ()) = tokio::join!(
				retry_inbox_uid(&shared, &account, InboxRetryUid { validity: 7, uid: 20 }),
				server
			);
			assert!(!result.unwrap());
			let thread = shared.store().thread("a", "m20@example.test");
			if archived {
				assert_eq!(thread[0].folder, ARCHIVE);
			} else {
				assert_eq!(thread[0].folder, INBOX);
				assert!(thread[0].seen);
			}
		}
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn inbox_retry_preserves_verified_rebind_or_absence_of_its_message() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		for (id, rebound_uid) in [
			("m20@example.test", Some(20)),
			("m20@example.test", Some(21)),
			("m20@example.test", None),
			("unrelated@example.test", None),
		] {
			let (account, listener) = listen().await;
			let (shared, _) = state(&account);
			let selected = SelectedMailbox {
				folder: INBOX,
				server: INBOX_NAME,
				validity: 8,
			};
			{
				let store = shared.store();
				store.sync_checkpoint("a", INBOX, INBOX_NAME, 7);
				let stale = Parsed {
					message_id: id.into(),
					..Default::default()
				};
				store.insert("a", INBOX, Some(1), false, false, &stale);
				assert_eq!(store.sync_checkpoint("a", INBOX, INBOX_NAME, 8), (None, true));
			}
			let server = async {
				let examined = "* 1 EXISTS\r\n* OK [UIDVALIDITY 8] stable\r\n@tag@ OK examine\r\n";
				let mut retry = flag_connection(&listener, examined).await;
				reply(
					&mut retry,
					"UID FETCH 20 (UID RFC822.SIZE)",
					"* 1 FETCH (UID 20 RFC822.SIZE 100)\r\n@tag@ OK size\r\n",
				)
				.await;
				let tag = expect_command(&mut retry, "UID FETCH 20 (UID FLAGS BODY.PEEK[])").await;

				let query = format!("UID SEARCH HEADER Message-ID \"<{id}>\"");
				let mut steps = vec![login()];
				if let Some(uid) = rebound_uid {
					steps.push(step(&query, &format!("* SEARCH {uid}\r\n@tag@ OK found\r\n")));
					steps.push(step(
						&format!("UID FETCH {uid} (UID FLAGS)"),
						&format!("* 1 FETCH (UID {uid} FLAGS (\\Seen))\r\n@tag@ OK flags\r\n"),
					));
				} else {
					steps.push(step(&query, "* SEARCH\r\n@tag@ OK gone\r\n"));
				}
				let (mut maintenance, maintenance_server) = script(steps).await;
				rebind_stale(&shared, &mut maintenance, "a", selected).await.unwrap();
				maintenance_server.await.unwrap();
				retry
					.write_all(body(20, false).replace("@tag@", &tag).as_bytes())
					.await
					.unwrap();
			};
			let (result, ()) = tokio::join!(
				retry_inbox_uid(&shared, &account, InboxRetryUid { validity: 8, uid: 20 }),
				server
			);
			assert_eq!(result.unwrap(), id != "m20@example.test");
			let store = shared.store();
			let thread = store.thread("a", id);
			if let Some(uid) = rebound_uid {
				assert_eq!(store.message_uid("a", INBOX, id), Some(uid));
				assert_eq!(thread[0].folder, INBOX);
				assert!(thread[0].seen);
			} else {
				assert_eq!(thread[0].folder, ARCHIVE);
				if id != "m20@example.test" {
					assert_eq!(store.message_uid("a", INBOX, "m20@example.test"), Some(20));
				}
			}
		}
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn inbox_retry_publishes_despite_unrelated_action_queue_and_completion() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		for (action_account, action_id, action_uid, already_archived) in [
			("b", "m20@example.test", 20, false),
			("b", "m20@example.test", 20, true),
			("a", "m21@example.test", 21, false),
		] {
			let (account, listener) = listen().await;
			let (shared, _) = state(&account);
			{
				let store = shared.store();
				store.sync_checkpoint("a", INBOX, INBOX_NAME, 7);
				if already_archived {
					let archived = Parsed {
						message_id: "m20@example.test".into(),
						..Default::default()
					};
					store.insert("a", ARCHIVE, None, true, false, &archived);
				}
			}
			let server = async {
				let mut io = flag_connection(
					&listener,
					"* 1 EXISTS\r\n* OK [UIDVALIDITY 7] selected\r\n@tag@ OK examine\r\n",
				)
				.await;
				reply(
					&mut io,
					"UID FETCH 20 (UID RFC822.SIZE)",
					"* 1 FETCH (UID 20 RFC822.SIZE 100)\r\n@tag@ OK size\r\n",
				)
				.await;
				let tag = expect_command(&mut io, "UID FETCH 20 (UID FLAGS BODY.PEEK[])").await;
				{
					let store = shared.store();
					let cached = Parsed {
						message_id: action_id.into(),
						..Default::default()
					};
					store.insert(action_account, INBOX, Some(action_uid), false, false, &cached);
					store.queue_action(action_account, "seen", &store.inbox_refs(action_account, action_id));
					store.set_seen(action_account, &[action_id.into()], true);
					store.action_done(action_account, store.actions(action_account)[0].id);
				}
				io.write_all(body(20, false).replace("@tag@", &tag).as_bytes())
					.await
					.unwrap();
			};
			let (result, ()) = tokio::join!(
				retry_inbox_uid(&shared, &account, InboxRetryUid { validity: 7, uid: 20 }),
				server
			);
			assert!(result.unwrap());
			let store = shared.store();
			assert!(store.thread("a", "m20@example.test")[0].body_loaded);
			assert_eq!(store.thread("a", "m20@example.test")[0].folder, INBOX);
			assert!(store.thread(action_account, action_id)[0].seen);
			assert!(store.actions(action_account).is_empty());
		}
	})
	.await
	.unwrap();
}

#[tokio::test]
#[ignore = "takes at least 130 seconds using the real clock"]
async fn inbox_retry_can_exceed_one_command_deadline_in_total() {
	tokio::time::timeout(Duration::from_secs(180), async {
		let (account, listener) = listen().await;
		let (shared, _) = state(&account);
		shared.store().sync_checkpoint("a", INBOX, INBOX_NAME, 7);
		let wake = Notify::new();
		let (slot, requests) = watch::channel(None);
		let _ = slot.send_replace(Some(InboxRetryUid { validity: 7, uid: 20 }));

		let server = async {
			let (socket, _) = listener.accept().await.unwrap();
			let mut io = BufReader::new(socket);
			io.write_all(b"* OK ready\r\n").await.unwrap();
			reply(&mut io, "LOGIN \"me\" \"pw\"", "@tag@ OK login\r\n").await;

			let tag = expect_command(&mut io, "EXAMINE \"INBOX\"").await;
			tokio::time::sleep(Duration::from_secs(65)).await;
			let selected = format!("* 1 EXISTS\r\n* OK [UIDVALIDITY 7] stable\r\n{tag} OK examine\r\n");
			io.write_all(selected.as_bytes()).await.unwrap();
			reply(
				&mut io,
				"UID FETCH 20 (UID RFC822.SIZE)",
				"* 1 FETCH (UID 20 RFC822.SIZE 100)\r\n@tag@ OK size\r\n",
			)
			.await;

			let tag = expect_command(&mut io, "UID FETCH 20 (UID FLAGS BODY.PEEK[])").await;
			tokio::time::sleep(Duration::from_secs(65)).await;
			io.write_all(body(20, false).replace("@tag@", &tag).as_bytes())
				.await
				.unwrap();
		};

		tokio::select! {
			() = recover_inbox(&shared, &account, &wake, &slot, requests) => panic!("retry worker exited"),
			() = async {
				tokio::join!(server, wake.notified());
			} => {}
		}
		assert!(slot.borrow().is_none());
		assert_eq!(shared.store().message_uid("a", INBOX, "m20@example.test"), Some(20));
	})
	.await
	.expect("retry worker should finish after both delayed commands");
}

#[tokio::test]
async fn inbox_retry_does_not_publish_after_live_scan_confirms_expunge() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		for present in [false, true] {
			let (account, listener) = listen().await;
			let (shared, events) = state(&account);
			{
				let store = shared.store();
				store.set_meta("synced:a", "1");
				store.sync_checkpoint("a", INBOX, INBOX_NAME, 7);
				store.advance_sync_checkpoint("a", INBOX, 7, 20);
			}
			let server = async {
				let examined = "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] stable\r\n@tag@ OK examine\r\n";
				let mut isolated = flag_connection(&listener, examined).await;
				reply(
					&mut isolated,
					"UID FETCH 20 (UID RFC822.SIZE)",
					"* 1 FETCH (UID 20 RFC822.SIZE 100)\r\n@tag@ OK size\r\n",
				)
				.await;
				let tag = expect_command(&mut isolated, "UID FETCH 20 (UID FLAGS BODY.PEEK[])").await;

				let search = if present {
					"* SEARCH 20\r\n@tag@ OK search\r\n"
				} else {
					"* SEARCH\r\n@tag@ OK search\r\n"
				};
				let (mut live, live_server) = script(vec![login(), step("UID SEARCH UID 20:20", search)]).await;
				let mailbox = async_imap::types::Mailbox {
					uid_validity: Some(7),
					uid_next: Some(21),
					..Default::default()
				};
				let mut retry = DeliveryRetry::inbox();
				retry.select(INBOX_NAME, 7);
				retry.lost(&[20]);
				assert!(!sync_new(
					&shared,
					&mut live,
					&account,
					(INBOX, INBOX_NAME),
					&mailbox,
					&mut false,
					&mut retry
				)
				.await
				.unwrap());
				live_server.await.unwrap();
				{
					let store = shared.store();
					assert!(store.thread("a", "m20@example.test").is_empty());
					let next = if present { 20 } else { 21 };
					assert_eq!(store.sync_checkpoint("a", INBOX, INBOX_NAME, 7).0, Some(next));
				}
				isolated
					.write_all(body(20, false).replace("@tag@", &tag).as_bytes())
					.await
					.unwrap();
			};
			let (result, ()) = tokio::join!(
				retry_inbox_uid(&shared, &account, InboxRetryUid { validity: 7, uid: 20 }),
				server
			);
			assert_eq!(result.unwrap(), present);
			assert_eq!(
				shared.store().message_uid("a", INBOX, "m20@example.test"),
				present.then_some(20)
			);
			assert_eq!(shared.store().thread("a", "m20@example.test").is_empty(), !present);
			let notifications = events
				.lock()
				.unwrap()
				.iter()
				.filter(|event| matches!(event, Event::Notify { .. }))
				.count();
			assert_eq!(notifications, usize::from(present));
		}
	})
	.await
	.unwrap();
}

#[test]
fn inbox_retry_observation_is_superseded_on_inbox_reset_or_account_removal() {
	let store = Store::in_memory();
	store.sync_checkpoint("a", INBOX, INBOX_NAME, 7);
	let before_reset = store.observe_inbox_retry("a", 20);
	store.sync_checkpoint("a", INBOX, INBOX_NAME, 8);
	assert!(before_reset.superseded());

	let before_removal = store.observe_inbox_retry("a", 20);
	store.forget_account("a");
	store.sync_checkpoint("a", INBOX, INBOX_NAME, 8);
	assert!(before_removal.superseded());
}

#[tokio::test]
async fn inbox_retry_does_not_publish_after_uidvalidity_changes() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let (account, listener) = listen().await;
		let (shared, events) = state(&account);
		shared.store().set_meta("synced:a", "1");
		shared.store().sync_checkpoint("a", INBOX, INBOX_NAME, 7);
		let server = async {
			let mut io = flag_connection(
				&listener,
				"* 1 EXISTS\r\n* OK [UIDVALIDITY 7] selected\r\n@tag@ OK examine\r\n",
			)
			.await;
			reply(
				&mut io,
				"UID FETCH 20 (UID RFC822.SIZE)",
				"* 1 FETCH (UID 20 RFC822.SIZE 100)\r\n@tag@ OK size\r\n",
			)
			.await;
			let tag = expect_command(&mut io, "UID FETCH 20 (UID FLAGS BODY.PEEK[])").await;
			shared.store().sync_checkpoint("a", INBOX, INBOX_NAME, 8);
			io.write_all(body(20, false).replace("@tag@", &tag).as_bytes())
				.await
				.unwrap();
		};
		let (result, ()) = tokio::join!(
			retry_inbox_uid(&shared, &account, InboxRetryUid { validity: 7, uid: 20 }),
			server
		);
		assert!(!result.unwrap());
		assert!(shared.store().sync_uids("a", INBOX, 20, 20, None).is_empty());
		assert!(events.lock().unwrap().is_empty());
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn unresolved_old_flags_do_not_block_idle_delivery() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		for rejected in [false, true] {
			let (account, listener) = listen().await;
			let (shared, _) = state(&account);
			{
				let store = shared.store();
				store.sync_checkpoint("a", INBOX, INBOX_NAME, 7);
				store.advance_sync_checkpoint("a", INBOX, 7, 4);
				for uid in 1..=3 {
					let parsed = Parsed {
						message_id: format!("old-{uid}"),
						date: now(),
						..Default::default()
					};
					store.insert("a", INBOX, Some(uid), false, true, &parsed);
				}
			}
			let wake = Notify::new();
			let reconnect = Notify::new();
			let connected = Notify::new();
			let mut backoff = MAX_BACKOFF;
			let mut retry = DeliveryRetry::default();
			let server = async {
				let (socket, _) = listener.accept().await.unwrap();
				let mut io = BufReader::new(socket);
				io.write_all(b"* OK ready\r\n").await.unwrap();
				reply(&mut io, "LOGIN \"me\" \"pw\"", "@tag@ OK login\r\n").await;
				let select = "SELECT \"INBOX\"";
				let stable =
					"* 2 EXISTS\r\n* OK [UIDVALIDITY 7] stable\r\n* OK [UIDNEXT 4] next\r\n@tag@ OK selected\r\n";
				let arrived =
					"* 3 EXISTS\r\n* OK [UIDVALIDITY 7] stable\r\n* OK [UIDNEXT 5] next\r\n@tag@ OK selected\r\n";
				reply(&mut io, select, stable).await;
				reply(
					&mut io,
					"CAPABILITY",
					"* CAPABILITY IMAP4rev1 IDLE\r\n@tag@ OK caps\r\n",
				)
				.await;
				reply(&mut io, select, stable).await;
				let tag = expect_command(&mut io, "IDLE").await;
				let mut maintenance = flag_connection(&listener, stable).await;
				let flags_tag = expect_command(&mut maintenance, "UID FETCH 1,2,3 (UID FLAGS)").await;
				io.write_all(b"+ idling\r\n* 3 EXISTS\r\n").await.unwrap();
				let mut done = String::new();
				io.read_line(&mut done).await.unwrap();
				assert_eq!(done, "DONE\r\n");
				io.write_all(format!("{tag} OK done\r\n").as_bytes()).await.unwrap();
				reply(&mut io, select, arrived).await;
				reply(&mut io, "UID SEARCH UID 4:4", "* SEARCH 4\r\n@tag@ OK search\r\n").await;
				reply(
					&mut io,
					"UID FETCH 4 (UID RFC822.SIZE)",
					"* 3 FETCH (UID 4 RFC822.SIZE 100)\r\n@tag@ OK size\r\n",
				)
				.await;
				reply(&mut io, "UID FETCH 4 (UID FLAGS BODY.PEEK[])", &body(4, false)).await;
				reply(&mut io, select, arrived).await;
				expect_command(&mut io, "IDLE").await;
				assert_eq!(shared.store().sync_uids("a", INBOX, 1, 4, None), [1, 2, 3, 4]);
				let status = if rejected { "NO" } else { "OK" };
				maintenance
					.write_all(
						format!(
					"* 1 FETCH (UID 1 FLAGS (\\Seen))\r\n* 2 FETCH (UID 2 RFC822.SIZE 100)\r\n{flags_tag} {status} flags\r\n"
				)
						.as_bytes(),
					)
					.await
					.unwrap();
				if rejected {
					reply(
						&mut maintenance,
						"UID SEARCH UID 1,2,3",
						"* SEARCH 1 2\r\n@tag@ OK present\r\n",
					)
					.await;
				} else {
					reply(
						&mut maintenance,
						"UID SEARCH UID 2,3",
						"* SEARCH 2\r\n@tag@ OK present\r\n",
					)
					.await;
				}
				while shared.store().sync_uids("a", INBOX, 3, 3, None) == [3] {
					tokio::task::yield_now().await;
				}
				reconnect.notify_one();
			};
			let (result, ()) = tokio::join!(
				session_loop(
					&shared,
					&account,
					&wake,
					&reconnect,
					&connected,
					(&mut backoff, &mut retry),
					false
				),
				server,
			);
			assert!(matches!(result, Ok(SessionEnd::Reconnect)));
			assert_eq!(backoff, MIN_BACKOFF);
			let store = shared.store();
			assert_eq!(store.sync_uids("a", INBOX, 1, 4, None), [1, 2, 4]);
			assert_eq!(
				store.thread_row(&account.as_ref(), "old-1", true).unwrap().unread,
				rejected
			);
			assert!(store.thread_row(&account.as_ref(), "old-2", true).unwrap().unread);
		}
	})
	.await
	.unwrap();
}

#[tokio::test]
async fn stalled_sent_list_does_not_delay_publication_or_the_clock() {
	tokio::time::timeout(TEST_TIMEOUT, async {
		let (account, listener) = listen().await;
		let (mut shared, _) = state(&account);
		let clock_changed = Arc::new(Notify::new());
		let event = clock_changed.clone();
		shared.sink = Box::new(move |e| {
			if matches!(e, Event::Changed { .. }) {
				event.notify_one();
			}
		});
		let shared = Arc::new(shared);
		let raw = b"From: me@example.test\r\nSubject: Sent\r\nMessage-ID: <sent@example.test>\r\n\r\nhello";
		let sent_at = now();
		let out = {
			let store = shared.store();
			store.queue_send(
				"a",
				raw,
				sent_at,
				Some(60),
				None,
				"sent@example.test",
				&["you@example.test".into()],
				None,
			);
			store.due_sends(sent_at).pop().unwrap()
		};
		publish_sent(&shared, account, out);
		// Local state and its event are synchronous, before the IMAP task can run.
		let thread = {
			let store = shared.store();
			assert!(store.due_sends(now()).is_empty());
			let thread = store.thread_of("a", "sent@example.test").unwrap();
			assert!(store.thread_state("a", &thread).remind_at.unwrap() >= sent_at + 60);
			thread
		};
		assert!(clock_changed.notified().now_or_never().is_some());
		let (socket, _) = listener.accept().await.unwrap();
		let mut stalled = BufReader::new(socket);
		stalled.write_all(b"* OK ready\r\n").await.unwrap();
		reply(&mut stalled, "LOGIN \"me\" \"pw\"", "@tag@ OK login\r\n").await;
		expect_command(&mut stalled, "LIST \"\" \"*\"").await;
		let clock = tokio::spawn(clock(shared.clone()));
		shared.store().set_snooze("a", &thread, Some(now()));
		shared.clock.notify_one();
		clock_changed.notified().await;
		assert!(shared.store().thread_state("a", &thread).snooze_until.is_none());
		clock.abort();
		assert!(clock.await.unwrap_err().is_cancelled());
	})
	.await
	.unwrap();
}
