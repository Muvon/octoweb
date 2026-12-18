//! Browser OAuth frames are private to a session's owning connection.

use super::{AgentEvent, Events, RUNTIME};
use ammonia::Url;
use axum::{
	extract::State,
	http::{HeaderMap, Method, StatusCode, Uri},
	response::{IntoResponse, Redirect, Response},
	routing::get,
	Router,
};
use serde_json::{json, Value};
use std::{
	collections::HashMap,
	io,
	net::{IpAddr, Ipv4Addr, TcpListener},
	sync::{LazyLock, Mutex},
	time::{Duration, Instant},
};

const CALLBACK: &str = "/oauth/callback";
const DONE: &str = "/oauth/done";
const PENDING_TTL: Duration = Duration::from_secs(300);
// Octomind's five-minute timer only covers the callback, not token exchange.
const RESULT_WAIT: Duration = Duration::from_secs(60);
const RESULT_TTL: Duration = Duration::from_secs(60);

static BROKER: LazyLock<io::Result<Broker>> = LazyLock::new(Broker::start);

struct Broker {
	redirect: String,
	authority: String,
	sessions: Mutex<HashMap<String, HashMap<String, Flow>>>,
}

struct Flow {
	server: String,
	host: String,
	via: Option<String>,
	state: String,
	phase: Phase,
	expires: Instant,
}

enum Phase {
	Pending(String),
	Opening(Launch),
	Answered(Answer),
	LocalExpired,
	Finished(&'static str),
}

#[derive(Clone)]
struct Launch {
	url: String,
	generation: u64,
}

enum Answer {
	Code(String),
	Error(String),
}

impl Flow {
	fn event(&self, id: &str) -> AgentEvent {
		AgentEvent::OAuth {
			id: id.into(),
			server: self.server.clone(),
			host: self.host.clone(),
			via: self.via.clone(),
			status: match self.phase {
				Phase::Pending(_) => "pending",
				Phase::Opening(_) => "opening",
				Phase::Answered(_) => "finishing",
				Phase::LocalExpired => "local_expired",
				Phase::Finished(status) => status,
			}
			.into(),
		}
	}

	fn answer(&mut self, answer: Answer, now: Instant) {
		self.phase = Phase::Answered(answer);
		// Keep an offline answer deliverable within the original callback window.
		self.expires = self.expires.max(now + RESULT_WAIT);
	}

	/// Expire an active flow or tell the broker its terminal metadata can be dropped.
	fn retain(&mut self, now: Instant) -> bool {
		if self.expires > now {
			return true;
		}
		if matches!(self.phase, Phase::LocalExpired | Phase::Finished(_)) {
			return false;
		}
		self.complete(Phase::LocalExpired, now);
		true
	}

	fn complete(&mut self, phase: Phase, now: Instant) {
		self.phase = phase;
		self.state = String::new();
		self.expires = now + RESULT_TTL;
	}
}

impl Broker {
	fn start() -> io::Result<Self> {
		let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
		listener.set_nonblocking(true)?;
		let authority = listener.local_addr()?.to_string();
		let listener = {
			let _runtime = RUNTIME.enter();
			tokio::net::TcpListener::from_std(listener)?
		};
		RUNTIME.spawn(async move {
			let Ok(broker) = &*BROKER else { return };
			let app = Router::new()
				.route(CALLBACK, get(callback))
				.route(
					DONE,
					get(|| async { page("Sign-in response received. You can return to Octoweb.") }),
				)
				.with_state(broker);
			if axum::serve(listener, app).await.is_err() {
				tracing::warn!("assistant OAuth loopback listener stopped");
			}
		});
		RUNTIME.spawn(async {
			let Ok(broker) = &*BROKER else { return };
			let mut tick = tokio::time::interval(RESULT_TTL);
			loop {
				tick.tick().await;
				let now = Instant::now();
				broker.sessions.lock().expect("OAuth sessions lock").retain(|_, flows| {
					flows.retain(|_, flow| flow.retain(now));
					!flows.is_empty()
				});
			}
		});
		Ok(Self {
			redirect: format!("http://{authority}{CALLBACK}"),
			authority,
			sessions: Mutex::default(),
		})
	}

	fn update<T>(&self, session: &str, id: &str, f: impl FnOnce(&mut Flow) -> T) -> Option<T> {
		let mut sessions = self.sessions.lock().expect("OAuth sessions lock");
		sessions.get_mut(session)?.get_mut(id).map(f)
	}

	fn launch_failed(&self, session: &str, id: &str, generation: u64) {
		self.update(session, id, |flow| {
			// A late error from an earlier launch cannot cancel a later Reopen.
			let now = Instant::now();
			if flow.expires > now && matches!(&flow.phase, Phase::Opening(launch) if launch.generation == generation) {
				flow.answer(Answer::Error("server_error".into()), now);
			}
		});
	}

	fn accept(&self, state: &str, answer: Answer) -> bool {
		let mut sessions = self.sessions.lock().expect("OAuth sessions lock");
		let now = Instant::now();
		let Some(flow) = sessions
			.values_mut()
			.flat_map(|flows| flows.values_mut())
			.find(|flow| flow.state == state && flow.expires > now && matches!(flow.phase, Phase::Opening(_)))
		else {
			return false;
		};
		flow.answer(answer, now);
		true
	}
}

/// Connection-local delivery flags; the flow, including a callback received
/// while offline, stays in the process broker until replay, result or expiry.
pub(super) struct Client {
	broker: &'static Broker,
	session: String,
	seen: HashMap<String, Delivery>,
}

#[derive(PartialEq)]
enum Delivery {
	AwaitingReplay,
	Waiting { finishing_shown: bool },
	Sent,
	Finished,
}

impl Client {
	pub(super) fn new(session: &str) -> io::Result<Self> {
		let broker = BROKER
			.as_ref()
			.map_err(|e| io::Error::new(e.kind(), "could not start assistant OAuth listener"))?;
		Ok(Self {
			broker,
			session: session.into(),
			seen: HashMap::new(),
		})
	}

	pub(super) fn redirect(&self) -> &str {
		&self.broker.redirect
	}

	pub(super) fn has_pending(&self) -> bool {
		self.broker
			.sessions
			.lock()
			.expect("OAuth sessions lock")
			.get(&self.session)
			.is_some_and(|flows| {
				flows.values().any(|flow| {
					flow.expires > Instant::now() && !matches!(flow.phase, Phase::LocalExpired | Phase::Finished(_))
				})
			})
	}

	pub(super) fn close(&self) {
		self.broker
			.sessions
			.lock()
			.expect("OAuth sessions lock")
			.remove(&self.session);
	}

	pub(super) fn on_frame(&mut self, frame: &Value, events: &Events) {
		let Some(id) = frame[if frame["type"] == "error" { "request_id" } else { "id" }].as_str() else {
			return;
		};
		if id.is_empty() || id.len() > 128 {
			return;
		}
		if frame["type"] == "error" {
			if self.seen.get(id) == Some(&Delivery::Sent) {
				self.finish(id, "failed", events);
			}
			return;
		}
		if frame["session_id"] != self.session {
			return;
		}
		match frame["type"].as_str() {
			Some("oauth_request") => self.request(id, frame, events),
			Some("oauth_result") => {
				let status = match frame["status"].as_str() {
					Some("connected") => "connected",
					Some("cancelled") => "cancelled",
					Some("failed") => "failed",
					Some("expired") => "expired",
					_ => return,
				};
				self.finish(id, status, events);
			}
			_ => {}
		}
	}

	fn request(&mut self, id: &str, frame: &Value, events: &Events) {
		if self
			.seen
			.get(id)
			.is_some_and(|delivery| *delivery != Delivery::AwaitingReplay)
		{
			return;
		}
		let Some(server) = frame["server"].as_str() else { return };
		let Some(raw) = frame["url"].as_str() else { return };
		let Some((host, state)) = authorization(raw, self.redirect()) else {
			return;
		};
		let mut sessions = self.broker.sessions.lock().expect("OAuth sessions lock");
		let duplicate_state = sessions.iter().any(|(session, flows)| {
			flows.iter().any(|(other_id, flow)| {
				(session != &self.session || other_id != id) && !flow.state.is_empty() && flow.state == state
			})
		});
		if duplicate_state {
			return;
		}
		let flow = sessions
			.entry(self.session.clone())
			.or_default()
			.entry(id.into())
			.or_insert_with(|| Flow {
				server: server.into(),
				host,
				via: frame["via"].as_str().map(str::to_owned),
				state: state.clone(),
				phase: Phase::Pending(raw.into()),
				expires: Instant::now() + PENDING_TTL,
			});
		if flow.state != state {
			return;
		}
		let event = (!matches!(flow.phase, Phase::Answered(_))).then(|| flow.event(id));
		drop(sessions);
		let finishing_shown = self.seen.get(id) == Some(&Delivery::AwaitingReplay);
		self.seen.insert(id.into(), Delivery::Waiting { finishing_shown });
		if let Some(event) = event {
			events.send(event);
		}
	}

	fn finish(&mut self, id: &str, status: &'static str, events: &Events) {
		let event = self
			.broker
			.update(&self.session, id, |flow| {
				let now = Instant::now();
				if matches!(flow.phase, Phase::Finished(_))
					|| (matches!(flow.phase, Phase::LocalExpired) && flow.expires <= now)
				{
					return None;
				}
				flow.complete(Phase::Finished(status), now);
				Some(flow.event(id))
			})
			.flatten();
		if let Some(event) = event {
			self.seen.insert(id.into(), Delivery::Finished);
			events.send(event);
		}
	}

	fn begin_action(&self, id: &str, open: bool) -> Option<(AgentEvent, Option<Launch>)> {
		if !matches!(self.seen.get(id), Some(Delivery::Waiting { .. })) {
			return None;
		}
		self.broker
			.update(&self.session, id, |flow| {
				let now = Instant::now();
				if flow.expires <= now {
					return None;
				}
				let launch = match (&mut flow.phase, open) {
					(Phase::Pending(url), true) => {
						let launch = Launch {
							url: std::mem::take(url),
							generation: 1,
						};
						flow.phase = Phase::Opening(launch.clone());
						Some(launch)
					}
					(Phase::Opening(launch), true) => {
						launch.generation += 1;
						Some(launch.clone())
					}
					(Phase::Pending(_) | Phase::Opening(_), false) => {
						flow.answer(Answer::Error("access_denied".into()), now);
						None
					}
					_ => return None,
				};
				Some((flow.event(id), launch))
			})
			.flatten()
	}

	pub(super) fn action(&self, id: &str, open: bool, events: &Events) {
		let Some((event, launch)) = self.begin_action(id, open) else {
			return;
		};
		if let Some(Launch { url, generation }) = launch {
			events.send(event);
			let (broker, session, id) = (self.broker, self.session.clone(), id.to_owned());
			open_safari(&url, move || broker.launch_failed(&session, &id, generation));
		}
	}

	pub(super) fn poll(&mut self, events: &Events) -> Vec<Value> {
		self.poll_at(events, Instant::now())
	}

	fn poll_at(&mut self, events: &Events, now: Instant) -> Vec<Value> {
		let mut responses = Vec::new();
		let mut updates = Vec::new();
		let mut sessions = self.broker.sessions.lock().expect("OAuth sessions lock");
		let Some(flows) = sessions.get_mut(&self.session) else {
			self.seen.clear();
			return responses;
		};
		flows.retain(|_, flow| flow.retain(now));
		self.seen.retain(|id, _| flows.contains_key(id));
		for (id, flow) in flows {
			let delivery = self.seen.get(id);
			match (&flow.phase, delivery) {
				(Phase::LocalExpired, delivery) if delivery != Some(&Delivery::Finished) => {
					updates.push(flow.event(id));
					self.seen.insert(id.clone(), Delivery::Finished);
				}
				(Phase::Answered(_), None) => {
					// A consumed response has no request to replay on rebind. Show
					// that it is finishing, but don't resend without a replay.
					updates.push(flow.event(id));
					self.seen.insert(id.clone(), Delivery::AwaitingReplay);
				}
				(Phase::Answered(answer), Some(Delivery::Waiting { finishing_shown })) => {
					if !finishing_shown {
						updates.push(flow.event(id));
					}
					let mut frame =
						json!({"type": "oauth_response", "session_id": self.session, "id": id, "state": flow.state});
					match answer {
						Answer::Code(code) => frame["code"] = json!(code),
						Answer::Error(error) => frame["error"] = json!(error),
					}
					responses.push(frame);
					self.seen.insert(id.clone(), Delivery::Sent);
				}
				_ => {}
			}
		}
		drop(sessions);
		for event in updates {
			events.send(event);
		}
		responses
	}
}

#[cfg(test)]
pub(super) mod tests {
	use super::*;

	#[test]
	fn oauth_authorization_uses_only_safe_urls_with_the_negotiated_redirect() {
		let redirect = "http://127.0.0.1:12345/oauth/callback";
		for (origin, host) in [("https://auth.example", "auth.example"), ("http://[::1]", "[::1]")] {
			let url = format!("{origin}/auth?redirect_uri={redirect}&state=%2BA");
			assert_eq!(authorization(&url, redirect), Some((host.into(), "+A".into())));
			assert!(authorization(&format!("{url}&state=other"), redirect).is_none());
			assert!(authorization(&format!("{url}&redirect_uri={redirect}"), redirect).is_none());
			assert!(authorization(&url, "http://127.0.0.1:12346/oauth/callback").is_none());
		}
		for origin in [
			"http://auth.example",
			"https://user:pass@auth.example",
			"file://auth.example",
		] {
			let url = format!("{origin}/auth?redirect_uri={redirect}&state=test");
			assert!(authorization(&url, redirect).is_none());
		}
	}

	#[test]
	fn oauth_callback_state_is_single_use_and_scoped_across_sessions() {
		let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
		let events = Events {
			tx,
			wake: std::sync::Arc::new(|| {}),
		};
		let mut a = Client::new("oauth-scope-a").unwrap();
		let mut b = Client::new("oauth-scope-b").unwrap();
		for (client, state) in [(&mut a, "scope-a"), (&mut b, "scope-b")] {
			let url = format!(
				"https://auth.example/auth?state={state}&redirect_uri={}",
				client.redirect()
			);
			client.on_frame(
				&json!({
					"type": "oauth_request", "session_id": client.session, "id": "same-id", "server": "calendar", "url": url,
				}),
				&events,
			);
			assert!(client.begin_action("same-id", true).is_some());
			assert!(matches!(rx.try_recv().unwrap(), AgentEvent::OAuth { status, .. } if status == "pending"));
		}
		assert!(matches!(
			b.begin_action("same-id", false),
			Some((AgentEvent::OAuth { .. }, None))
		));
		assert!(b.begin_action("same-id", true).is_none());
		assert!(!b.broker.accept("scope-b", Answer::Code("not-a-second-answer".into())));
		assert!(a.poll(&events).is_empty());
		assert_eq!(
			b.poll(&events),
			[json!({
				"type": "oauth_response", "session_id": "oauth-scope-b", "id": "same-id",
				"state": "scope-b", "error": "access_denied",
			})]
		);
		assert!(matches!(rx.try_recv().unwrap(), AgentEvent::OAuth { status, .. } if status == "finishing"));
		a.broker
			.update(&a.session, "same-id", |flow| flow.expires = Instant::now());
		assert!(!a.broker.accept("scope-a", Answer::Code("after-expiry".into())));
		assert!(a.poll(&events).is_empty());
		assert!(matches!(rx.try_recv().unwrap(), AgentEvent::OAuth { status, .. } if status == "local_expired"));
		for client in [a, b] {
			client.close();
		}
	}

	#[test]
	fn oauth_callback_near_deadline_gets_a_separate_result_wait_after_rebind() {
		let (mut client, events, mut rx) = test_flow("oauth-result-wait");
		let callback_deadline = Instant::now() + Duration::from_secs(1);
		client
			.broker
			.update(&client.session, "test", |flow| flow.expires = callback_deadline);
		assert!(client.broker.accept(&client.session, Answer::Code("code".into())));
		let mut rebound = Client::new(&client.session).unwrap();
		assert_eq!(
			client.poll_at(&events, callback_deadline).len(),
			1,
			"callback did not survive the original deadline"
		);
		assert!(matches!(rx.try_recv().unwrap(), AgentEvent::OAuth { status, .. } if status == "finishing"));
		for open in [true, false] {
			assert!(client.begin_action("test", open).is_none());
		}
		assert!(
			rebound.poll_at(&events, callback_deadline).is_empty(),
			"rebind resent without a replay"
		);
		assert!(matches!(rx.try_recv().unwrap(), AgentEvent::OAuth { status, .. } if status == "finishing"));
		let result = json!({"type": "oauth_result", "session_id": client.session, "id": "test", "status": "connected"});
		rebound.on_frame(&result, &events);
		assert!(matches!(rx.try_recv().unwrap(), AgentEvent::OAuth { status, .. } if status == "connected"));
		rebound.close();
	}

	#[test]
	fn oauth_server_result_overrides_local_expiry_after_rebind() {
		let (mut client, events, mut rx) = test_flow("oauth-local-expiry");
		assert!(client.broker.accept(&client.session, Answer::Code("code".into())));
		assert_eq!(client.poll(&events).len(), 1);
		while rx.try_recv().is_ok() {}
		client
			.broker
			.update(&client.session, "test", |flow| flow.expires = Instant::now());
		assert!(client.poll(&events).is_empty());
		assert!(matches!(rx.try_recv().unwrap(), AgentEvent::OAuth { status, .. } if status == "local_expired"));
		let mut rebound = Client::new(&client.session).unwrap();
		let result = json!({"type": "oauth_result", "session_id": client.session, "id": "test", "status": "connected"});
		rebound.on_frame(&result, &events);
		assert!(matches!(rx.try_recv().unwrap(), AgentEvent::OAuth { status, .. } if status == "connected"));
		rebound.on_frame(&result, &events);
		assert!(rx.try_recv().is_err());
		rebound.close();
	}

	fn test_flow(session: &str) -> (Client, Events, tokio::sync::mpsc::UnboundedReceiver<AgentEvent>) {
		let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
		let events = Events {
			tx,
			wake: std::sync::Arc::new(|| {}),
		};
		let mut client = Client::new(session).unwrap();
		let url = format!(
			"https://auth.example/auth?state={session}&redirect_uri={}",
			client.redirect()
		);
		client.on_frame(
			&json!({"type": "oauth_request", "session_id": session, "id": "test", "server": "calendar", "url": url}),
			&events,
		);
		assert!(matches!(rx.try_recv().unwrap(), AgentEvent::OAuth { status, .. } if status == "pending"));
		assert!(client.begin_action("test", true).is_some());
		(client, events, rx)
	}

	/// Advance the exact Open transition without launching Safari during a test.
	pub(in crate::agent) fn test_open(session: &str, request: &Value) {
		let mut client = Client::new(session).unwrap();
		let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
		let events = Events {
			tx,
			wake: std::sync::Arc::new(|| {}),
		};
		client.on_frame(request, &events);
		let id = request["id"].as_str().unwrap();
		let (event, first) = client.begin_action(id, true).unwrap();
		assert!(matches!(event, AgentEvent::OAuth { status, .. } if status == "opening"));
		let first = first.unwrap();
		assert_eq!(Some(first.url.as_str()), request["url"].as_str());
		let (event, reopened) = client.begin_action(id, true).unwrap();
		assert!(matches!(event, AgentEvent::OAuth { status, .. } if status == "opening"));
		let reopened = reopened.unwrap();
		assert_eq!(first.url, reopened.url);
		assert_ne!(first.generation, reopened.generation);
		client.broker.launch_failed(session, id, first.generation);
		assert!(client.poll(&events).is_empty());
	}
}

fn unique_query(url: &Url, key: &str) -> Option<Option<String>> {
	let mut values = url.query_pairs().filter(|(name, _)| name == key);
	let first = values.next().map(|(_, value)| value.into_owned());
	values.next().is_none().then_some(first)
}

fn authorization(raw: &str, redirect: &str) -> Option<(String, String)> {
	if raw.bytes().any(|b| b.is_ascii_control() || b == b' ' || b == b'\\') {
		return None;
	}
	let url = Url::parse(raw).ok()?;
	let host = url.host_str()?;
	let loopback = host == "localhost"
		|| host
			.trim_matches(['[', ']'])
			.parse::<IpAddr>()
			.is_ok_and(|ip| ip.is_loopback());
	if !(url.scheme() == "https" || url.scheme() == "http" && loopback)
		|| !url.username().is_empty()
		|| url.password().is_some()
		|| unique_query(&url, "redirect_uri")?? != redirect
	{
		return None;
	}
	let state = unique_query(&url, "state")??;
	(!state.is_empty() && state.len() <= 512).then(|| (host.into(), state))
}

async fn callback(State(broker): State<&'static Broker>, method: Method, uri: Uri, headers: HeaderMap) -> Response {
	// axum routes HEAD through GET too; the callback must only consume a GET.
	let result = || {
		if method != Method::GET || uri.scheme().is_some() || headers.get("host")?.to_str().ok()? != broker.authority {
			return None;
		}
		let url = Url::parse(&format!("{}?{}", broker.redirect, uri.query()?)).ok()?;
		let state = unique_query(&url, "state")??;
		let answer = match (unique_query(&url, "code")?, unique_query(&url, "error")?) {
			(Some(code), None) if !code.is_empty() && code.len() <= 8192 => Answer::Code(code),
			(None, Some(error)) if !error.is_empty() && error.len() <= 256 => Answer::Error(error),
			_ => return None,
		};
		(!state.is_empty() && state.len() <= 512 && broker.accept(&state, answer)).then_some(())
	};
	if result().is_some() {
		(
			[("cache-control", "no-store"), ("referrer-policy", "no-referrer")],
			Redirect::to(DONE),
		)
			.into_response()
	} else {
		(
			StatusCode::BAD_REQUEST,
			page("This sign-in response does not match an open request."),
		)
			.into_response()
	}
}

fn page(message: &'static str) -> impl IntoResponse {
	(
		[("cache-control", "no-store"), ("referrer-policy", "no-referrer")],
		message,
	)
}

fn open_safari(raw: &str, failed: impl Fn() + Send + Sync + 'static) {
	use objc2_app_kit::{NSWorkspace, NSWorkspaceOpenConfiguration};
	use objc2_foundation::{NSArray, NSString, NSURL};

	let workspace = NSWorkspace::sharedWorkspace();
	let Some(app) = workspace.URLForApplicationWithBundleIdentifier(&NSString::from_str("com.apple.Safari")) else {
		failed();
		return;
	};
	let Some(url) = NSURL::URLWithString(&NSString::from_str(raw)) else {
		failed();
		return;
	};
	let completion = block2::RcBlock::new(move |_, error: *mut objc2_foundation::NSError| {
		if !error.is_null() {
			failed();
		}
	});
	workspace.openURLs_withApplicationAtURL_configuration_completionHandler(
		&NSArray::from_retained_slice(&[url]),
		&app,
		&NSWorkspaceOpenConfiguration::new(),
		Some(&completion),
	);
}
