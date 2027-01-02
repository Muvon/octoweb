//! Files an agent on another machine brings over, so it can upload them to a website from this Mac.
//!
//! `browser_receive_file` hands out a ticket, and the file's bytes come in over HTTP PUT. The ticket
//! stands in the address and is the only proof asked for: it takes one file of the declared size,
//! once, and only for a short while.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures::StreamExt;
use tokio::io::AsyncWriteExt;

pub(super) const TICKET_VALID_FOR: Duration = Duration::from_secs(10 * 60);
/// A received file stays this long, so there is time to upload it more than once.
const KEPT_FOR: Duration = Duration::from_secs(60 * 60);
const MAX_WAITING: usize = 16;
const MAX_BYTES: u64 = 1 << 30;

struct Ticket {
	path: PathBuf,
	bytes: u64,
	until: Instant,
}

/// The tickets waiting for their file, shared between the tool and the upload route.
#[derive(Clone, Default)]
pub(super) struct Tickets(Arc<Mutex<HashMap<String, Ticket>>>);

impl Tickets {
	/// Returns a new ticket and where its file will be.
	pub(super) fn offer(&self, name: &str, bytes: u64) -> Result<(String, PathBuf), String> {
		if name.trim().is_empty() {
			return Err("name must be the file's name, for example post.png".to_string());
		}
		if bytes == 0 || bytes > MAX_BYTES {
			return Err(format!("bytes must be between 1 and {MAX_BYTES}, got {bytes}"));
		}
		let folder = std::env::temp_dir().join("octoweb-received");
		remove_old(&folder);
		let mut tickets = self.0.lock().unwrap();
		tickets.retain(|_, ticket| Instant::now() < ticket.until);
		if tickets.len() >= MAX_WAITING {
			return Err(format!(
				"{MAX_WAITING} files are already expected. Send them, or wait until their urls expire."
			));
		}
		let ticket = super::random_token();
		let path = folder.join(&ticket).join(safe_name(name));
		tickets.insert(
			ticket.clone(),
			Ticket {
				path: path.clone(),
				bytes,
				until: Instant::now() + TICKET_VALID_FOR,
			},
		);
		Ok((ticket, path))
	}

	fn take(&self, ticket: &str) -> Option<Ticket> {
		let found = self.0.lock().unwrap().remove(ticket)?;
		(Instant::now() < found.until).then_some(found)
	}
}

/// The name comes from another machine: it must not lead out of the ticket's folder.
fn safe_name(name: &str) -> String {
	let last = name.rsplit('/').next().unwrap_or_default();
	let safe: String = last
		.chars()
		.map(|c| {
			if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') {
				c
			} else {
				'_'
			}
		})
		.collect();
	match safe.trim_start_matches('.') {
		"" => "file".to_string(),
		safe => safe.to_string(),
	}
}

fn remove_old(folder: &Path) {
	// No folder yet: nothing was ever received.
	let Ok(entries) = std::fs::read_dir(folder) else {
		return;
	};
	for entry in entries.flatten() {
		let age = entry
			.metadata()
			.and_then(|metadata| metadata.modified())
			.ok()
			.and_then(|modified| modified.elapsed().ok());
		if age.is_some_and(|age| age > KEPT_FOR) {
			if let Err(error) = std::fs::remove_dir_all(entry.path()) {
				tracing::warn!(%error, "could not delete an old received file");
			}
		}
	}
}

/// `PUT /upload/{ticket}`
pub(super) async fn receive(
	State(tickets): State<Tickets>,
	axum::extract::Path(ticket): axum::extract::Path<String>,
	body: Body,
) -> Response {
	let Some(Ticket { path, bytes, .. }) = tickets.take(&ticket) else {
		return StatusCode::NOT_FOUND.into_response();
	};
	match store(&path, bytes, body).await {
		Ok(received) => axum::Json(serde_json::json!({ "path": path, "bytes": received })).into_response(),
		Err(status) => {
			// A cut-off file must not be uploaded anywhere. It may not have been created at all.
			let _ = tokio::fs::remove_file(&path).await;
			status.into_response()
		}
	}
}

/// Writes the body to `path` as it arrives, at most `limit` bytes.
async fn store(path: &Path, limit: u64, body: Body) -> Result<u64, StatusCode> {
	let failed = |error: std::io::Error| {
		tracing::warn!(%error, "could not store a received file");
		StatusCode::INTERNAL_SERVER_ERROR
	};
	let folder = path.parent().expect("a received file is in its ticket's folder");
	tokio::fs::create_dir_all(folder).await.map_err(failed)?;
	let mut file = tokio::fs::File::create(path).await.map_err(failed)?;
	let mut chunks = body.into_data_stream();
	let mut received = 0;
	while let Some(chunk) = chunks.next().await {
		let chunk = chunk.map_err(|_| StatusCode::BAD_REQUEST)?;
		received += chunk.len() as u64;
		if received > limit {
			return Err(StatusCode::PAYLOAD_TOO_LARGE);
		}
		file.write_all(&chunk).await.map_err(failed)?;
	}
	file.flush().await.map_err(failed)?;
	Ok(received)
}
