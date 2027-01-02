//! Credentials and the HTTP boundary for the tunnel-only listener.

use std::collections::HashMap;
use std::sync::Arc;

/// Request header naming the caller's workspace. Its value is that workspace's
/// token, minted at registration. Absent → the first workspace, which is what
/// keeps agent configs written before workspaces existed working unchanged.
pub const WORKSPACE_HEADER: &str = "x-octoweb-workspace";

/// What a token grants. Every token names a workspace; tokens minted for one
/// agent process also name the sidebar session that spawned it, which is how
/// `render_ui` puts its surface in the chat the user is actually talking to.
#[derive(Clone)]
pub struct TokenScope {
	pub workspace_id: String,
	pub session_id: Option<u64>,
}

/// token → scope, shared between the HTTP thread and the main loop.
pub type WorkspaceTokens = Arc<std::sync::RwLock<HashMap<String, TokenScope>>>;

/// The secrets remote agents hold, one per workspace, in the login Keychain: an agent connected once
/// stays connected when Octoweb restarts.
#[cfg(not(test))]
pub(super) mod keychain {
	use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

	const SERVICE: &str = "octoweb.mcp-tunnel";

	/// Every profile has a workspace called `default`, so the profile is part of the name.
	fn account(workspace_id: &str) -> String {
		format!("{} {workspace_id}", crate::config::base_dir().display())
	}

	pub fn read(workspace_id: &str) -> Result<Option<String>, String> {
		match get_generic_password(SERVICE, &account(workspace_id)) {
			Ok(secret) => String::from_utf8(secret).map(Some).map_err(|e| e.to_string()),
			Err(e) if e.code() == crate::mail::KEYCHAIN_ITEM_NOT_FOUND => Ok(None),
			Err(e) => Err(e.to_string()),
		}
	}

	pub fn save(workspace_id: &str, secret: &str) -> Result<(), String> {
		set_generic_password(SERVICE, &account(workspace_id), secret.as_bytes()).map_err(|e| e.to_string())
	}

	pub fn forget(workspace_id: &str) {
		// Most workspaces never had one.
		let _ = delete_generic_password(SERVICE, &account(workspace_id));
	}
}

/// Tests must not touch the Keychain of whoever runs them.
#[cfg(test)]
pub(super) mod keychain {
	use std::collections::HashMap;
	use std::sync::{LazyLock, Mutex};

	static SECRETS: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Mutex::default);

	pub fn read(workspace_id: &str) -> Result<Option<String>, String> {
		Ok(SECRETS.lock().unwrap().get(workspace_id).cloned())
	}

	pub fn save(workspace_id: &str, secret: &str) -> Result<(), String> {
		SECRETS.lock().unwrap().insert(workspace_id.into(), secret.into());
		Ok(())
	}

	pub fn forget(workspace_id: &str) {
		SECRETS.lock().unwrap().remove(workspace_id);
	}
}

/// What the user lets agents behind the tunnel use. They control the browser unless
/// `read_only` is on; everything beyond the browser is shared one switch at a time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RemoteAccess {
	pub read_only: bool,
	pub mail: bool,
	pub calendar: bool,
	pub tasks: bool,
	pub uploads: bool,
}

/// `RemoteAccess` as the HTTP thread reads it and Settings changes it.
pub type SharedRemoteAccess = Arc<std::sync::RwLock<RemoteAccess>>;

impl RemoteAccess {
	pub fn of(cfg: &crate::config::Config) -> Self {
		Self {
			read_only: cfg.mcp_remote_read_only,
			mail: cfg.mcp_remote_mail,
			calendar: cfg.mcp_remote_calendar,
			tasks: cfg.mcp_remote_tasks,
			uploads: cfg.mcp_remote_uploads,
		}
	}

	pub(super) fn allows(self, tool: &rmcp::model::Tool) -> bool {
		let shared = match tool.name.as_ref() {
			// The card would open in a sidebar chat, and a remote agent has none.
			"render_ui" => false,
			// The index holds the pages of every workspace, a remote secret opens one.
			"browser_search_history_content" => false,
			// The clip is a file on this Mac, which a remote agent can neither read nor delete.
			"browser_start_video" | "browser_stop_video" => false,
			// One names files on this Mac, so it can send any of them to a website. The other writes files here.
			"browser_upload_file" | "browser_receive_file" => self.uploads,
			"mail_add_tasks" => self.mail && self.tasks,
			name if name.starts_with("browser_") => true,
			name if name.starts_with("mail_") => self.mail,
			name if name.starts_with("calendar_") => self.calendar,
			name if name.starts_with("tasks_") => self.tasks,
			_ => false,
		};
		let reads = tool.annotations.as_ref().and_then(|hints| hints.read_only_hint) == Some(true);
		shared && (reads || !self.read_only)
	}
}

/// Never trust the routing header on the tunnel. Only the authenticated bearer
/// chooses the workspace, even when the client also supplies routing metadata.
fn tunnel_workspace(headers: &axum::http::HeaderMap, tokens: &WorkspaceTokens) -> Option<axum::http::HeaderValue> {
	use axum::http::header::AUTHORIZATION;
	let mut values = headers.get_all(AUTHORIZATION).iter();
	let (scheme, token) = values.next()?.to_str().ok()?.split_once(' ')?;
	if values.next().is_some() || !scheme.eq_ignore_ascii_case("Bearer") {
		return None;
	}
	let tokens = tokens.read().ok()?;
	tokens.get(token).filter(|s| s.session_id.is_none())?;
	let mut header = axum::http::HeaderValue::from_str(token).ok()?;
	header.set_sensitive(true);
	Some(header)
}

pub(super) async fn authenticate_tunnel(
	axum::extract::State(tokens): axum::extract::State<WorkspaceTokens>,
	mut request: axum::extract::Request,
	next: axum::middleware::Next,
) -> axum::response::Response {
	use axum::http::{header, StatusCode};
	use axum::response::IntoResponse;
	let Some(token) = tunnel_workspace(request.headers(), &tokens) else {
		return (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")]).into_response();
	};
	request.headers_mut().remove(header::AUTHORIZATION);
	request.headers_mut().insert(WORKSPACE_HEADER, token);
	next.run(request).await
}

#[cfg(test)]
mod tests {
	use super::*;
	use axum::http::{header::AUTHORIZATION, HeaderMap, HeaderValue};

	#[tokio::test]
	async fn tunnel_requires_auth_before_dispatch_and_replaces_the_routing_header() {
		use axum::{middleware, routing::post, Router};
		use tokio::io::{AsyncReadExt, AsyncWriteExt};

		let tokens: WorkspaceTokens = Arc::default();
		tokens.write().unwrap().insert(
			"key-a".into(),
			TokenScope {
				workspace_id: "a".into(),
				session_id: None,
			},
		);
		let app = Router::new()
			.route(
				"/mcp",
				post(|headers: HeaderMap| async move {
					assert!(!headers.contains_key(AUTHORIZATION));
					assert_eq!(&headers[WORKSPACE_HEADER], "key-a");
					"workspace A"
				}),
			)
			.layer(middleware::from_fn_with_state(tokens.clone(), authenticate_tunnel));
		let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
		let addr = listener.local_addr().unwrap();
		let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
		for (auth, status) in [
			("", 401),
			("Authorization: Bearer other", 401),
			("Authorization: Bearer key-a", 200),
		] {
			let mut conn = tokio::net::TcpStream::connect(addr).await.unwrap();
			let req = format!("POST /mcp HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: 0\r\nX-Octoweb-Workspace: key-b\r\n{auth}\r\n\r\n");
			conn.write_all(req.as_bytes()).await.unwrap();
			let mut reply = String::new();
			conn.read_to_string(&mut reply).await.unwrap();
			assert!(reply.starts_with(&format!("HTTP/1.1 {status} ")), "{reply}");
			assert_eq!(reply.ends_with("workspace A"), status == 200);
		}
		server.abort();
	}

	#[test]
	fn only_a_live_workspace_bearer_can_choose_the_route() {
		let tokens: WorkspaceTokens = Arc::default();
		for (key, session_id) in [("workspace-a", None), ("chat-a", Some(1))] {
			tokens.write().unwrap().insert(
				key.into(),
				TokenScope {
					workspace_id: "a".into(),
					session_id,
				},
			);
		}
		let mut headers = HeaderMap::new();
		headers.insert(WORKSPACE_HEADER, HeaderValue::from_static("workspace-b"));
		assert!(tunnel_workspace(&headers, &tokens).is_none());
		for value in ["Basic workspace-a", "Bearer ", "Bearer stale", "Bearer chat-a"] {
			headers.insert(AUTHORIZATION, HeaderValue::from_static(value));
			assert!(tunnel_workspace(&headers, &tokens).is_none());
		}
		headers.insert(AUTHORIZATION, HeaderValue::from_static("bearer workspace-a"));
		assert_eq!(tunnel_workspace(&headers, &tokens).unwrap(), "workspace-a");
		headers.append(AUTHORIZATION, HeaderValue::from_static("Bearer workspace-b"));
		assert!(tunnel_workspace(&headers, &tokens).is_none());
		headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer workspace-a"));
		tokens.write().unwrap().clear();
		assert!(tunnel_workspace(&headers, &tokens).is_none());
	}
}
