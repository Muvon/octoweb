//! "Connect to Octomind": hands a workspace's tunnel secret to the user's Octomind Cloud account.
//!
//! The user types the address their tunnel has. Octoweb first asks that address for a value only its
//! own tunnel listener knows, so nothing is offered to a wrong or stale address. Then it opens the
//! Octomind panel with the address and a one-time code. Once the user allows it there, Octomind's
//! server brings the code to `/connect` and gets the secret. The secret itself never stands in a web
//! address, where the history keeps it and agents can read it.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use crate::http;

const PANEL: &str = "https://octomind.run";
/// Long enough to sign in to the panel first.
const OFFER_VALID_FOR: Duration = Duration::from_secs(10 * 60);
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
/// A tunnel that started just now takes a moment until its name is known and its requests arrive.
const CHECK_TRIES: usize = 8;
const CHECK_PAUSE: Duration = Duration::from_secs(3);
/// What DNS allows for one part of a name.
const MAX_LABEL: usize = 63;

/// A secret waiting for Octomind's server to fetch it, once.
struct Offer {
	code: String,
	/// Answered to anyone who asks: it shows which listener an address leads to and opens nothing.
	proof: String,
	secret: String,
	until: Instant,
}

/// The offer under way, shared between the tunnel listener and the main loop.
#[derive(Clone, Default)]
pub struct Connection(Arc<Mutex<Option<Offer>>>);

impl Connection {
	/// Makes an offer and returns its code and proof. An earlier one ends.
	pub(super) fn offer(&self, secret: String) -> (String, String) {
		let (code, proof) = (super::random_token(), super::random_token());
		*self.0.lock().unwrap() = Some(Offer {
			code: code.clone(),
			proof: proof.clone(),
			secret,
			until: Instant::now() + OFFER_VALID_FOR,
		});
		(code, proof)
	}

	/// Ends the offer with this code. One made since stays.
	fn withdraw(&self, code: &str) {
		self.0.lock().unwrap().take_if(|offer| offer.code == code);
	}

	/// The secret of a pending offer is no longer good.
	pub fn clear(&self) {
		*self.0.lock().unwrap() = None;
	}

	fn proof(&self) -> Option<String> {
		let offer = self.0.lock().unwrap();
		offer
			.as_ref()
			.filter(|offer| Instant::now() < offer.until)
			.map(|offer| offer.proof.clone())
	}

	fn redeem(&self, code: &str) -> Option<String> {
		let offer = self
			.0
			.lock()
			.unwrap()
			.take_if(|offer| offer.code == code || Instant::now() >= offer.until)?;
		(offer.code == code && Instant::now() < offer.until).then_some(offer.secret)
	}

	/// Checks that `host` leads to this Octoweb, then gives `done` the panel page to open.
	pub fn start(&self, host: String, secret: String, done: impl FnOnce(Result<String, String>) + Send + 'static) {
		let connection = self.clone();
		let (code, proof) = connection.offer(secret);
		std::thread::spawn(move || {
			let checked = tokio::runtime::Builder::new_current_thread()
				.enable_all()
				.build()
				.map_err(|e| e.to_string())
				.and_then(|runtime| runtime.block_on(check(&host, &proof)));
			if checked.is_err() {
				connection.withdraw(&code);
			}
			done(checked.map(|()| format!("{}/app/connect/octoweb#address={host}&code={code}", panel())));
		});
	}
}

/// `OCTOWEB_PANEL` names another panel, to try the whole way against a development one.
fn panel() -> String {
	std::env::var("OCTOWEB_PANEL").unwrap_or_else(|_| PANEL.into())
}

async fn check(host: &str, proof: &str) -> Result<(), String> {
	let mut checked = ask(host, proof).await;
	for _ in 1..CHECK_TRIES {
		if checked.is_ok() {
			break;
		}
		tokio::time::sleep(CHECK_PAUSE).await;
		checked = ask(host, proof).await;
	}
	checked
}

async fn ask(host: &str, proof: &str) -> Result<(), String> {
	let mut request = http::Request::new("GET", &format!("https://{host}/connect"));
	request.timeout = Some(CHECK_TIMEOUT);
	request.fresh_name = true;
	let answer = http::send(request).await.map_err(|error| {
		tracing::debug!(%error, host, "tunnel address did not answer");
		format!("{host} does not answer. Check that the tunnel is running and try again.")
	})?;
	if answer.ok() && answer.body.trim() == proof {
		return Ok(());
	}
	tracing::debug!(status = answer.status, host, "tunnel address leads elsewhere");
	Err(format!(
		"{host} does not lead to this Octoweb (it answered {}). Check that the tunnel is running and points to Octoweb's port.",
		answer.status
	))
}

/// The host in a tunnel address as people paste it: with or without `https://` and `/mcp`.
/// `None` for anything Octomind would refuse: another scheme, a port, a path or an IP address.
pub fn host_of(address: &str) -> Option<String> {
	let address = address.trim().to_ascii_lowercase();
	let host = address.strip_prefix("https://").unwrap_or(&address);
	let host = host.trim_end_matches('/');
	let host = host.strip_suffix("/mcp").unwrap_or(host);
	let label = |part: &str| {
		(1..=MAX_LABEL).contains(&part.len())
			&& !part.starts_with('-')
			&& !part.ends_with('-')
			&& part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
	};
	let (_, top) = host.rsplit_once('.')?;
	(host.split('.').all(label) && top.starts_with(|c: char| c.is_ascii_alphabetic())).then(|| host.to_string())
}

/// `GET /connect` on the tunnel listener.
pub(super) async fn prove(State(connection): State<Connection>) -> Response {
	connection
		.proof()
		.map_or_else(|| StatusCode::NOT_FOUND.into_response(), IntoResponse::into_response)
}

/// `POST /connect` on the tunnel listener: the code goes in, the secret comes out.
pub(super) async fn redeem(State(connection): State<Connection>, body: axum::body::Bytes) -> Response {
	let code = serde_json::from_slice::<serde_json::Value>(&body)
		.ok()
		.and_then(|body| body["code"].as_str().map(str::to_string));
	match code.and_then(|code| connection.redeem(&code)) {
		Some(secret) => axum::Json(serde_json::json!({ "token": secret })).into_response(),
		None => StatusCode::NOT_FOUND.into_response(),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_pasted_address_becomes_its_host() {
		for address in [
			"octoweb.example.com",
			" https://Octoweb.example.com/ ",
			"https://octoweb.example.com/mcp",
			"octoweb.example.com/mcp/",
		] {
			assert_eq!(host_of(address).as_deref(), Some("octoweb.example.com"), "{address}");
		}
		for address in [
			"",
			"localhost",
			"http://octoweb.example.com",
			"https://octoweb.example.com:8443",
			"https://octoweb.example.com/other",
			"https://me@octoweb.example.com",
			"octoweb.example.com?x=1",
			"127.0.0.1",
			"-a.example.com",
			"a..example.com",
			"a.example.com; rm",
		] {
			assert_eq!(host_of(address), None, "{address}");
		}
	}

	#[test]
	fn a_code_opens_the_secret_once() {
		let connection = Connection::default();
		assert_eq!(connection.proof(), None);
		let (code, proof) = connection.offer("secret".into());
		assert_eq!(connection.proof(), Some(proof.clone()));
		assert_ne!(code, proof);
		assert_eq!(connection.redeem(&proof), None, "the public value opens nothing");
		assert_eq!(connection.redeem("wrong"), None);
		assert_eq!(
			connection.redeem(&code).as_deref(),
			Some("secret"),
			"a wrong code leaves the offer"
		);
		assert_eq!(connection.redeem(&code), None);
		assert_eq!(connection.proof(), None);
	}

	#[test]
	fn an_offer_ends_by_time_by_withdrawal_and_with_its_secret() {
		let connection = Connection::default();
		let (code, _) = connection.offer("old".into());
		connection.0.lock().unwrap().as_mut().unwrap().until = Instant::now();
		assert_eq!(connection.proof(), None);
		assert_eq!(connection.redeem(&code), None);

		let (first, _) = connection.offer("first".into());
		let (second, _) = connection.offer("second".into());
		connection.withdraw(&first);
		assert_eq!(connection.redeem(&first), None);
		assert_eq!(connection.redeem(&second).as_deref(), Some("second"));

		let (code, _) = connection.offer("replaced".into());
		connection.clear();
		assert_eq!(connection.redeem(&code), None);
	}
}
