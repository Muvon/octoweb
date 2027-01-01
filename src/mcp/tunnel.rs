//! Runs `cloudflared` for the user, so a remote agent can reach Octoweb without anyone typing
//! commands: a temporary address in one click, or the user's own domain, for which Octoweb also signs
//! in to Cloudflare, creates the tunnel and points the domain at it.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the files of a tunnel begin with, before the workspace's id.
const FILES: &str = "mcp-tunnel-";
const STARTING: &str = "Starting the tunnel…";
const POLL: Duration = Duration::from_millis(200);
const MIN_BACKOFF: Duration = Duration::from_secs(2);
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// A tunnel that held this long was fine, so the next restart is quick again.
const STABLE_AFTER: Duration = Duration::from_secs(60);
/// The user's own `config.yml` may hold ingress rules, and those would win over our address.
const NO_CONFIG: [&str; 3] = ["--config", "/dev/null", "--no-autoupdate"];

#[derive(Clone, Debug, PartialEq)]
pub enum Plan {
	/// A random address, new with every start.
	Temporary,
	/// `host` under a domain in the user's Cloudflare account. `set_up` when the user pressed Start:
	/// only then may Cloudflare's sign-in page open and DNS change.
	Own { host: String, set_up: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
	Working(&'static str),
	/// The tunnel is up at this host.
	Connected(String),
	Failed(String),
}

impl Status {
	pub fn to_json(&self) -> serde_json::Value {
		match self {
			Self::Working(text) => serde_json::json!({ "state": "connecting", "text": text }),
			Self::Connected(host) => {
				serde_json::json!({ "state": "connected", "text": format!("Running at https://{host}"), "host": host })
			}
			Self::Failed(text) => serde_json::json!({ "state": "failed", "text": text }),
		}
	}
}

#[derive(Default)]
struct Process {
	stopped: bool,
	child: Option<Child>,
}

/// The tunnels that run, one per workspace at most. Call `stop_all` before quitting: the processes would
/// outlive Octoweb.
#[derive(Default)]
pub struct Tunnels {
	running: HashMap<String, Tunnel>,
	starts: u64,
}

struct Tunnel {
	process: Arc<Mutex<Process>>,
	files: Files,
	/// Which start it is, so a late word from one that was stopped is told apart.
	start: u64,
	status: Status,
}

impl Tunnels {
	/// Starts the workspace's tunnel, in place of the one it has. `port` is where its listener is; without
	/// one nothing starts: another program holds that port, and the tunnel would publish it. `report` gets
	/// the number of this start and its status, which goes to `heard`.
	pub fn start(
		&mut self,
		workspace: &str,
		plan: Plan,
		port: Option<u16>,
		report: impl Fn(u64, Status) + Send + 'static,
	) {
		self.stop(workspace);
		self.starts += 1;
		let start = self.starts;
		let process = Arc::new(Mutex::new(Process::default()));
		let files = Files::of(workspace);
		let run = Run {
			process: process.clone(),
			files: files.clone(),
			report: Box::new(move |status| report(start, status)),
		};
		std::thread::Builder::new()
			.name("mcp-tunnel".into())
			.spawn(move || run.supervise(&plan, port))
			.expect("failed to spawn the tunnel thread");
		self.running.insert(
			workspace.to_string(),
			Tunnel {
				process,
				files,
				start,
				status: Status::Working(STARTING),
			},
		);
	}

	/// Keeps what a tunnel reported. False when it came from one that was stopped since.
	pub fn heard(&mut self, workspace: &str, start: u64, status: Status) -> bool {
		match self.running.get_mut(workspace).filter(|tunnel| tunnel.start == start) {
			Some(tunnel) => {
				tunnel.status = status;
				true
			}
			None => false,
		}
	}

	pub fn status(&self, workspace: &str) -> Option<&Status> {
		self.running.get(workspace).map(|tunnel| &tunnel.status)
	}

	pub fn stop(&mut self, workspace: &str) {
		let Some(tunnel) = self.running.remove(workspace) else {
			return;
		};
		let mut process = tunnel.process.lock().unwrap();
		process.stopped = true;
		if let Some(mut child) = process.child.take() {
			let _ = child.kill();
			let _ = child.wait();
		}
		let _ = std::fs::remove_file(&tunnel.files.pid);
	}

	pub fn stop_all(&mut self) {
		for workspace in self.running.keys().cloned().collect::<Vec<_>>() {
			self.stop(&workspace);
		}
	}

	/// The workspace was deleted.
	pub fn forget(&mut self, workspace: &str) {
		self.stop(workspace);
		// Most workspaces never had one.
		let _ = std::fs::remove_file(Files::of(workspace).credentials);
	}
}

/// The supervising thread's side of a `Tunnel`.
struct Run {
	process: Arc<Mutex<Process>>,
	files: Files,
	report: Box<dyn Fn(Status) + Send>,
}

impl Run {
	fn supervise(&self, plan: &Plan, port: Option<u16>) {
		self.say(Status::Working(STARTING));
		let Some(port) = port else {
			return self.say(Status::Failed(
				"Another program uses this workspace's port for remote agents. Close it and restart Octoweb.".into(),
			));
		};
		let Some(cloudflared) = installed() else {
			return self.say(Status::Failed(
				"cloudflared is not installed. Run brew install cloudflared in Terminal, then press Start.".into(),
			));
		};
		let args = match plan {
			Plan::Temporary => temporary_args(port),
			Plan::Own { host, set_up } => {
				let ready = if *set_up {
					self.set_up(&cloudflared, host)
				} else {
					Ok(())
				};
				match ready.and_then(|()| tunnel_id(&self.files.credentials)) {
					Ok(id) => own_args(port, &self.files.credentials, &id),
					Err(error) => return self.say(Status::Failed(error)),
				}
			}
		};
		let mut backoff = MIN_BACKOFF;
		loop {
			self.say(Status::Working(STARTING));
			let began = Instant::now();
			let host = match plan {
				Plan::Temporary => None,
				Plan::Own { host, .. } => Some(host.clone()),
			};
			let Some(ended) = self.hold(&cloudflared, &args, host) else {
				return;
			};
			self.say(Status::Failed(ended));
			// Its address is gone with it, so nobody would find a new one.
			if *plan == Plan::Temporary {
				return;
			}
			if began.elapsed() >= STABLE_AFTER {
				backoff = MIN_BACKOFF;
			}
			if !self.pause(backoff) {
				return;
			}
			backoff = (backoff * 2).min(MAX_BACKOFF);
		}
	}

	/// Under the lock, so nothing is reported after `stop` returned.
	fn say(&self, status: Status) {
		let process = self.process.lock().unwrap();
		if !process.stopped {
			(self.report)(status);
		}
	}

	/// False when the tunnel was stopped meanwhile.
	fn pause(&self, time: Duration) -> bool {
		let until = Instant::now() + time;
		while Instant::now() < until {
			if self.process.lock().unwrap().stopped {
				return false;
			}
			std::thread::sleep(POLL);
		}
		true
	}

	fn spawn(&self, cloudflared: &Path, args: &[String]) -> Result<ChildStderr, String> {
		let mut process = self.process.lock().unwrap();
		if process.stopped {
			return Err("Stopped".into());
		}
		let mut child = Command::new(cloudflared)
			.args(args)
			.stdin(Stdio::null())
			.stdout(Stdio::null())
			.stderr(Stdio::piped())
			.spawn()
			.map_err(|e| format!("Could not start cloudflared: {e}"))?;
		let _ = std::fs::write(&self.files.pid, child.id().to_string());
		let stderr = child.stderr.take().expect("cloudflared's stderr is piped");
		process.child = Some(child);
		Ok(stderr)
	}

	/// Whether the process that just closed its output ended well. `None` when it was stopped.
	fn finish(&self) -> Option<bool> {
		let mut child = self.process.lock().unwrap().child.take()?;
		let _ = std::fs::remove_file(&self.files.pid);
		Some(child.wait().is_ok_and(|status| status.success()))
	}

	/// Runs one setup command and returns what it logged.
	fn step(&self, cloudflared: &Path, args: &[&str]) -> Result<String, String> {
		let args: Vec<String> = args.iter().map(ToString::to_string).collect();
		let stderr = self.spawn(cloudflared, &args)?;
		let log: Vec<String> = BufReader::new(stderr).lines().map_while(Result::ok).collect();
		match self.finish() {
			Some(true) => Ok(log.join("\n")),
			_ => Err(log.iter().rev().find(|line| !line.trim().is_empty()).map_or_else(
				|| "cloudflared ended without a message".to_string(),
				|line| readable(line).to_string(),
			)),
		}
	}

	/// Cloudflare sign-in, the tunnel and the domain. Each part is skipped when it is already there.
	fn set_up(&self, cloudflared: &Path, host: &str) -> Result<(), String> {
		let certificate = certificate_path();
		if !certificate.exists() {
			self.say(Status::Working(
				"Cloudflare opened in your browser. Sign in there and choose your domain.",
			));
			self.step(cloudflared, &["tunnel", "login"])
				.map_err(|error| format!("The Cloudflare sign-in did not finish: {error}"))?;
		}
		self.say(Status::Working("Setting up the tunnel and your domain…"));
		let name = tunnel_name(host);
		let credentials = self.files.credentials.to_string_lossy();
		// cloudflared refuses to write over an older file, which may belong to a deleted tunnel.
		let _ = std::fs::remove_file(&*credentials);
		let existing = self.step(cloudflared, &["tunnel", "token", "--cred-file", &credentials, &name]);
		if existing.is_err() {
			self.step(
				cloudflared,
				&["tunnel", "create", "--credentials-file", &credentials, &name],
			)
			.map_err(|error| format!("The tunnel was not created: {error}"))?;
		}
		let log = self
			.step(cloudflared, &["tunnel", "route", "dns", &name, host])
			.map_err(|error| {
				format!("{host} was not pointed at the tunnel: {error}. If the name is in use, choose another one or delete its DNS record in Cloudflare.")
			})?;
		match added_name(&log) {
			// A name outside the domain chosen at sign-in gets that domain appended.
			Some(added) if added != host => Err(format!(
				"{host} is not under the domain you chose at the Cloudflare sign-in, so Cloudflare created {added} instead: \
				 delete that DNS record. To choose another domain, delete {} and press Start again.",
				certificate.display()
			)),
			_ => Ok(()),
		}
	}

	/// Runs the tunnel until its process ends and says why it did. `None` when it was stopped.
	fn hold(&self, cloudflared: &Path, args: &[String], mut host: Option<String>) -> Option<String> {
		let stderr = match self.spawn(cloudflared, args) {
			Ok(stderr) => stderr,
			Err(error) => return Some(error),
		};
		let mut connected = false;
		let mut trouble = None;
		for line in BufReader::new(stderr).lines().map_while(Result::ok) {
			tracing::debug!(line, "cloudflared");
			if host.is_none() {
				host = quick_host(&line);
			}
			if line.contains(" ERR ") || !line.contains("Z ") {
				trouble = Some(readable(&line).to_string());
			}
			// cloudflared reconnects on its own and logs this each time.
			if !connected && line.contains("Registered tunnel connection") {
				if let Some(host) = &host {
					connected = true;
					self.say(Status::Connected(host.clone()));
				}
			}
		}
		self.finish()?;
		Some(format!(
			"The tunnel ended: {}",
			trouble.as_deref().unwrap_or("cloudflared stopped")
		))
	}
}

fn temporary_args(port: u16) -> Vec<String> {
	["tunnel"]
		.into_iter()
		.chain(NO_CONFIG)
		.map(str::to_string)
		.chain(origin_args(port))
		.collect()
}

fn own_args(port: u16, credentials: &Path, tunnel_id: &str) -> Vec<String> {
	let credentials = credentials.to_string_lossy().into_owned();
	["tunnel"]
		.into_iter()
		.chain(NO_CONFIG)
		.map(str::to_string)
		.chain(["run".to_string(), "--credentials-file".to_string(), credentials])
		.chain(origin_args(port))
		.chain([tunnel_id.to_string()])
		.collect()
}

fn origin_args(port: u16) -> [String; 4] {
	[
		"--url".into(),
		format!("http://127.0.0.1:{port}"),
		"--http-host-header".into(),
		"localhost".into(),
	]
}

/// Apps started from the Dock do not get the shell's PATH, so Homebrew's places come first.
fn installed() -> Option<PathBuf> {
	let on_path = std::env::var_os("PATH").unwrap_or_default();
	["/opt/homebrew/bin", "/usr/local/bin"]
		.into_iter()
		.map(PathBuf::from)
		.chain(std::env::split_paths(&on_path))
		.map(|dir| dir.join("cloudflared"))
		.find(|path| path.is_file())
}

/// Where `cloudflared tunnel login` leaves the user's Cloudflare sign-in.
fn certificate_path() -> PathBuf {
	dirs::home_dir()
		.unwrap_or_default()
		.join(".cloudflared")
		.join("cert.pem")
}

/// A tunnel's name in the user's Cloudflare account. Each address has its own tunnel: one that two
/// workspaces ran would give its requests to either of them.
fn tunnel_name(host: &str) -> String {
	format!("octoweb-{}", host.replace('.', "-"))
}

/// What the tunnel of one workspace keeps on disk.
#[derive(Clone)]
struct Files {
	credentials: PathBuf,
	pid: PathBuf,
}

impl Files {
	fn of(workspace: &str) -> Self {
		let file = |kind: &str| files_dir().join(format!("{FILES}{workspace}.{kind}"));
		Self {
			credentials: file("json"),
			pid: file("pid"),
		}
	}
}

fn files_dir() -> PathBuf {
	crate::config::base_dir().join("octoweb")
}

fn tunnel_id(credentials: &Path) -> Result<String, String> {
	std::fs::read_to_string(credentials)
		.ok()
		.and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
		.and_then(|json| json["TunnelID"].as_str().map(str::to_string))
		.ok_or_else(|| "The tunnel is not set up on this Mac. Press Start to set it up.".to_string())
}

/// Ends every `cloudflared` that a crash left running. Call it once, before the first start.
pub fn reap_orphans() {
	for entry in std::fs::read_dir(files_dir()).into_iter().flatten().flatten() {
		let name = entry.file_name();
		let name = name.to_string_lossy();
		if name.starts_with(FILES) && name.ends_with(".pid") {
			reap_orphan(&entry.path());
		}
	}
}

/// The pid may be another program's by now.
fn reap_orphan(pid_file: &Path) {
	let Some(pid) = std::fs::read_to_string(pid_file)
		.ok()
		.and_then(|pid| pid.trim().parse::<libc::pid_t>().ok())
	else {
		return;
	};
	let _ = std::fs::remove_file(pid_file);
	let command = Command::new("ps")
		.args(["-p", &pid.to_string(), "-o", "command="])
		.output()
		.map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
		.unwrap_or_default();
	if command.contains("cloudflared tunnel ") {
		tracing::info!(pid, "stopping a tunnel left by a previous run");
		unsafe {
			libc::kill(pid, libc::SIGTERM);
		}
	}
}

/// The random address in a log line of a temporary tunnel.
fn quick_host(line: &str) -> Option<String> {
	line.split_whitespace()
		.filter_map(|word| word.strip_prefix("https://"))
		.find(|host| host.ends_with(".trycloudflare.com") && *host != "api.trycloudflare.com")
		.map(str::to_string)
}

/// The name `route dns` says it created; `None` when it was there before.
fn added_name(log: &str) -> Option<&str> {
	log.split_once("Added CNAME ")?.1.split_whitespace().next()
}

/// A log line without its time and level.
fn readable(line: &str) -> &str {
	[" ERR ", " WRN ", " INF "]
		.into_iter()
		.find_map(|level| line.split_once(level))
		.map_or(line, |(_, text)| text)
		.trim()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn log_lines_are_understood() {
		let line = "2027-01-01T06:00:00Z INF |  https://two-words.trycloudflare.com                 |";
		assert_eq!(quick_host(line).as_deref(), Some("two-words.trycloudflare.com"));
		assert_eq!(quick_host("ERR failed: https://api.trycloudflare.com refused"), None);

		let added = "2027-01-01T06:00:00Z INF Added CNAME mac.example.com which will route to this tunnel tunnelID=1";
		assert_eq!(added_name(added), Some("mac.example.com"));
		assert_eq!(
			added_name("INF mac.example.com is already configured to route to your tunnel"),
			None
		);
		assert_eq!(readable("2027-01-01T06:00:00Z ERR no such tunnel"), "no such tunnel");
		assert_eq!(readable("plain message"), "plain message");
	}

	#[test]
	fn nothing_is_published_without_our_own_listener() {
		let (tx, rx) = std::sync::mpsc::channel();
		let mut tunnels = Tunnels::default();
		tunnels.start("no-listener", Plan::Temporary, None, move |_, status| {
			let _ = tx.send(status);
		});
		assert!(matches!(rx.recv().unwrap(), Status::Working(_)));
		let status = rx.recv_timeout(Duration::from_secs(10)).unwrap();
		assert!(
			matches!(&status, Status::Failed(text) if text.contains("port")),
			"{status:?}"
		);
	}

	#[test]
	fn each_workspace_has_its_own_tunnel() {
		let mut tunnels = Tunnels::default();
		for workspace in ["tunnel-a", "tunnel-b"] {
			tunnels.start(workspace, Plan::Temporary, None, |_, _| {});
		}
		let up = |host: &str| Status::Connected(host.into());
		assert!(tunnels.heard("tunnel-a", 1, up("a.example.com")));
		assert!(tunnels.heard("tunnel-b", 2, up("b.example.com")));
		tunnels.stop("tunnel-a");
		assert_eq!(tunnels.status("tunnel-a"), None);
		assert_eq!(tunnels.status("tunnel-b"), Some(&up("b.example.com")));
		tunnels.start("tunnel-b", Plan::Temporary, None, |_, _| {});
		assert!(!tunnels.heard("tunnel-b", 2, up("late.example.com")));
		assert_ne!(tunnel_name("a.example.com"), tunnel_name("b.example.com"));
		assert_ne!(Files::of("tunnel-a").credentials, Files::of("tunnel-b").credentials);
	}

	#[test]
	#[ignore = "opens a public Cloudflare tunnel; needs cloudflared and the network"]
	fn a_temporary_tunnel_leads_to_this_octoweb() {
		const WAIT: Duration = Duration::from_secs(60);
		let mut handle = crate::mcp::spawn_mcp_server(0, crate::mcp::RemoteAccess::default(), || {});
		let port = handle.open_remote("tunnel-test", None, &[]);
		let (tx, rx) = std::sync::mpsc::channel();
		let mut tunnels = Tunnels::default();
		tunnels.start("tunnel-test", Plan::Temporary, port, move |_, status| {
			let _ = tx.send(status);
		});
		let host = loop {
			match rx.recv_timeout(WAIT).unwrap() {
				Status::Connected(host) => break host,
				Status::Working(_) => {}
				Status::Failed(error) => panic!("{error}"),
			}
		};
		let (tx, rx) = std::sync::mpsc::channel();
		handle.connect_octomind("tunnel-test", host.clone(), move |page| {
			let _ = tx.send(page);
		});
		let page = rx.recv_timeout(WAIT * 2).unwrap();
		tunnels.stop_all();
		assert!(page.as_ref().is_ok_and(|url| url.contains(&host)), "{page:?}");
	}
}
