//! macOS-level permissions for Octoweb as a whole: default browser,
//! notifications, location, camera, microphone and Full Disk Access.
//!
//! macOS keeps every grant itself, so nothing is stored here: each status is
//! read live. None of them is needed to browse. A permission is asked for
//! when a feature first needs it; the Permissions tab in Settings lists all
//! of them, asks for the ones never asked, and links to System Settings for
//! the ones macOS has turned off (macOS shows a refused prompt only once).

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::OnceLock;

use block2::RcBlock;
use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send};
use objc2_foundation::NSString;
use serde::{Deserialize, Serialize};

use crate::site_permissions::Kind;

#[link(name = "AVFoundation", kind = "framework")]
extern "C" {
	static AVMediaTypeVideo: *const NSString;
	static AVMediaTypeAudio: *const NSString;
}

/// AVAuthorizationStatus and UNAuthorizationStatus both start at
/// NotDetermined = 0 and then differ.
const NOT_DETERMINED: isize = 0;
/// AVAuthorizationStatus: Restricted = 1, Denied = 2, Authorized = 3.
const AV_AUTHORIZED: isize = 3;
/// UNAuthorizationStatus: Denied = 1, Authorized = 2, Provisional = 3.
const UN_DENIED: isize = 1;
const UN_AUTHORIZED: isize = 2;
/// The notification status before macOS has answered the first query.
const UN_UNKNOWN: isize = -1;
/// UNAuthorizationOptionSound | UNAuthorizationOptionAlert
const NOTIFICATION_OPTIONS: usize = 6;

/// Any web address: macOS names the app that opens it.
const BROWSER_PROBE_URL: &str = "https://example.com";
/// Setting the handler for http makes macOS ask once and move https with it.
const BROWSER_SCHEME: &str = "http";
/// A file macOS lets only apps with Full Disk Access open.
const TCC_DATABASE: &str = "Library/Application Support/com.apple.TCC/TCC.db";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
	DefaultBrowser,
	Notifications,
	Location,
	Camera,
	Microphone,
	FullDiskAccess,
}

/// Display order in the Permissions tab.
const PERMISSIONS: [Permission; 6] = [
	Permission::DefaultBrowser,
	Permission::Notifications,
	Permission::Location,
	Permission::Camera,
	Permission::Microphone,
	Permission::FullDiskAccess,
];

impl From<Kind> for Permission {
	fn from(kind: Kind) -> Self {
		match kind {
			Kind::Camera => Permission::Camera,
			Kind::Microphone => Permission::Microphone,
			Kind::Location => Permission::Location,
		}
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
	Granted,
	/// macOS has not asked the user yet, so Octoweb can still ask.
	NotAsked,
	/// Refused or restricted: only System Settings can change it.
	Denied,
}

/// What the Permissions tab asks for.
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Action {
	Request {
		permission: Permission,
	},
	OpenSettings {
		permission: Permission,
	},
	/// Drop every saved camera / microphone / location answer of one site.
	ForgetSite {
		origin: String,
	},
	/// Read the statuses again, after the user was in System Settings.
	Refresh,
}

static WAKE: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();
static NOTIFICATION_STATUS: AtomicIsize = AtomicIsize::new(UN_UNKNOWN);
static NOTIFICATION_REFUSED: AtomicBool = AtomicBool::new(false);

/// Register how the event loop learns that a status may have changed.
/// macOS answers prompts on its own threads.
pub fn set_wake(wake: impl Fn() + Send + Sync + 'static) {
	let _ = WAKE.set(Box::new(wake));
}

/// A status may have changed: have the event loop show it.
pub fn changed() {
	if let Some(wake) = WAKE.get() {
		wake();
	}
}

pub fn status(permission: Permission) -> Status {
	match permission {
		Permission::DefaultBrowser if is_default_browser() => Status::Granted,
		Permission::DefaultBrowser => Status::NotAsked,
		Permission::Notifications => match NOTIFICATION_STATUS.load(Ordering::Relaxed) {
			UN_UNKNOWN | NOT_DETERMINED => Status::NotAsked,
			UN_DENIED => Status::Denied,
			_ => Status::Granted,
		},
		Permission::Location => match crate::geolocation::system_access() {
			Some(true) => Status::Granted,
			Some(false) => Status::Denied,
			None => Status::NotAsked,
		},
		// SAFETY: the media types are constant NSStrings exported by AVFoundation.
		Permission::Camera => capture_status(unsafe { AVMediaTypeVideo }),
		Permission::Microphone => capture_status(unsafe { AVMediaTypeAudio }),
		Permission::FullDiskAccess if full_disk_access() => Status::Granted,
		Permission::FullDiskAccess => Status::NotAsked,
	}
}

/// Have macOS ask the user. It asks once: after a refusal this does nothing
/// and the status reads Denied.
pub fn request(permission: Permission) {
	// A bare binary has no identity macOS can grant to, and a camera or
	// microphone request without the bundle's usage text ends the process.
	if !crate::macos::bundled() {
		return;
	}
	match permission {
		Permission::DefaultBrowser => request_default_browser(),
		Permission::Notifications => request_notifications(false),
		Permission::Location => crate::geolocation::request_system_access(),
		// SAFETY: the media types are constant NSStrings exported by AVFoundation.
		Permission::Camera => request_capture(unsafe { AVMediaTypeVideo }),
		Permission::Microphone => request_capture(unsafe { AVMediaTypeAudio }),
		// macOS has no prompt for Full Disk Access.
		Permission::FullDiskAccess => open_settings(permission),
	}
}

/// Open the System Settings pane where the user changes this permission.
pub fn open_settings(permission: Permission) {
	let pane = match permission {
		Permission::DefaultBrowser => "com.apple.Desktop-Settings.extension",
		Permission::Notifications => "com.apple.Notifications-Settings.extension",
		Permission::Location => "com.apple.preference.security?Privacy_LocationServices",
		Permission::Camera => "com.apple.preference.security?Privacy_Camera",
		Permission::Microphone => "com.apple.preference.security?Privacy_Microphone",
		Permission::FullDiskAccess => "com.apple.preference.security?Privacy_AllFiles",
	};
	crate::macos::open_external_url(&format!("x-apple.systempreferences:{pane}"));
}

/// Ask macOS for the notification status, which it only gives asynchronously.
pub fn refresh() {
	if !crate::macos::bundled() {
		return;
	}
	// SAFETY: plain UserNotifications calls; the block is copied by the center.
	unsafe {
		let center: *mut AnyObject = msg_send![class!(UNUserNotificationCenter), currentNotificationCenter];
		if center.is_null() {
			return;
		}
		let done = RcBlock::new(|settings: *mut AnyObject| {
			if settings.is_null() {
				return;
			}
			let status: isize = msg_send![settings, authorizationStatus];
			if NOTIFICATION_STATUS.swap(status, Ordering::Relaxed) != status {
				changed();
			}
		});
		let _: () = msg_send![center, getNotificationSettingsWithCompletionHandler: &*done];
	}
}

/// Ask for notifications. With for_alert the request comes from a meeting
/// alert, where a refusal is worth telling the user about once. The caller
/// has checked that the app runs from a bundle.
pub fn request_notifications(for_alert: bool) {
	// SAFETY: plain UserNotifications calls; the block is copied by the center.
	unsafe {
		let center: *mut AnyObject = msg_send![class!(UNUserNotificationCenter), currentNotificationCenter];
		if center.is_null() {
			return;
		}
		let done = RcBlock::new(move |granted: Bool, _error: *mut AnyObject| {
			let granted = granted.as_bool();
			NOTIFICATION_STATUS.store(if granted { UN_AUTHORIZED } else { UN_DENIED }, Ordering::Relaxed);
			if for_alert && !granted {
				NOTIFICATION_REFUSED.store(true, Ordering::Relaxed);
			}
			changed();
		});
		let _: () = msg_send![center, requestAuthorizationWithOptions: NOTIFICATION_OPTIONS, completionHandler: &*done];
	}
}

/// Whether a meeting alert was refused notifications since the last call.
pub fn take_notification_refusal() -> bool {
	NOTIFICATION_REFUSED.swap(false, Ordering::Relaxed)
}

pub fn apply(action: Action) {
	match action {
		Action::Request { permission } => request(permission),
		Action::OpenSettings { permission } => open_settings(permission),
		Action::ForgetSite { origin } => crate::site_permissions::forget_origin(&origin),
		Action::Refresh => refresh(),
	}
}

/// One permission as the Permissions tab and the first-run page show it:
/// {id, name, why, state, granted, action: {op, label} | null}.
pub fn entry(permission: Permission) -> serde_json::Value {
	let (name, why) = match permission {
		Permission::DefaultBrowser => ("Default browser", "Links you click in other apps open in Octoweb."),
		Permission::Notifications => ("Notifications", "A meeting alert when Octoweb is in the background."),
		Permission::Location => ("Location", "For sites you allow to see where you are, such as maps."),
		Permission::Camera => ("Camera", "For sites you allow to use it, such as video calls."),
		Permission::Microphone => (
			"Microphone",
			"For sites you allow to use it, such as calls and voice input.",
		),
		Permission::FullDiskAccess => (
			"Full Disk Access",
			"Only needed to import Safari's history, which macOS protects.",
		),
	};
	let status = status(permission);
	let in_macos_settings = Some(("open_settings", "Open macOS Settings"));
	let (state, action) = if permission != Permission::FullDiskAccess && !crate::macos::bundled() {
		("Not available in a development build", None)
	} else {
		match (permission, status) {
			(Permission::DefaultBrowser, Status::Granted) => ("Octoweb is the default", None),
			(Permission::DefaultBrowser, _) => ("Not the default", Some(("request", "Make default"))),
			(_, Status::Granted) => ("Allowed", None),
			(Permission::FullDiskAccess, _) => ("Off", in_macos_settings),
			(_, Status::NotAsked) => ("Not asked yet", Some(("request", "Ask"))),
			(_, Status::Denied) => ("Off in macOS Settings", in_macos_settings),
		}
	};
	serde_json::json!({
		"id": permission,
		"name": name,
		"why": why,
		"state": state,
		"granted": status == Status::Granted,
		"action": action.map(|(op, label)| serde_json::json!({ "op": op, "label": label })),
	})
}

/// Script that fills the Permissions tab: the macOS-level permissions and
/// every site with a saved answer.
pub fn settings_script() -> String {
	let system: Vec<serde_json::Value> = PERMISSIONS.iter().map(|&p| entry(p)).collect();
	format!(
		"window.__setPermissions && window.__setPermissions({})",
		serde_json::json!({ "system": system, "sites": crate::site_permissions::sites() })
	)
}

fn capture_status(media: *const NSString) -> Status {
	// SAFETY: a class method that takes one of AVFoundation's media types.
	let status: isize = unsafe { msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: media] };
	match status {
		NOT_DETERMINED => Status::NotAsked,
		AV_AUTHORIZED => Status::Granted,
		_ => Status::Denied,
	}
}

fn request_capture(media: *const NSString) {
	let done = RcBlock::new(|_granted: Bool| changed());
	// SAFETY: a class method; the block is copied by AVFoundation.
	unsafe {
		let _: () = msg_send![class!(AVCaptureDevice), requestAccessForMediaType: media, completionHandler: &*done];
	}
}

/// The running app bundle's URL.
unsafe fn own_bundle_url() -> *mut AnyObject {
	let bundle: *mut AnyObject = msg_send![class!(NSBundle), mainBundle];
	if bundle.is_null() {
		return std::ptr::null_mut();
	}
	msg_send![bundle, bundleURL]
}

unsafe fn url_path(url: *mut AnyObject) -> Option<String> {
	if url.is_null() {
		return None;
	}
	let path: *mut NSString = msg_send![url, path];
	(!path.is_null()).then(|| (*path).to_string())
}

fn is_default_browser() -> bool {
	// SAFETY: NSWorkspace and NSURL calls with retained or null-checked arguments.
	unsafe {
		let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
		let probe = NSString::from_str(BROWSER_PROBE_URL);
		let probe: *mut AnyObject = msg_send![class!(NSURL), URLWithString: &*probe];
		if workspace.is_null() || probe.is_null() {
			return false;
		}
		let handler: *mut AnyObject = msg_send![workspace, URLForApplicationToOpenURL: probe];
		match (url_path(handler), url_path(own_bundle_url())) {
			(Some(handler), Some(own)) => handler == own,
			_ => false,
		}
	}
}

/// macOS shows its own confirmation, so the answer arrives later.
fn request_default_browser() {
	let done = RcBlock::new(|_error: *mut AnyObject| changed());
	// SAFETY: NSWorkspace call with a null-checked URL; the block is copied.
	unsafe {
		let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
		let own = own_bundle_url();
		if workspace.is_null() || own.is_null() {
			return;
		}
		let scheme = NSString::from_str(BROWSER_SCHEME);
		let _: () = msg_send![
			workspace,
			setDefaultApplicationAtURL: own,
			toOpenURLsWithScheme: &*scheme,
			completionHandler: &*done
		];
	}
}

/// macOS has no query for Full Disk Access: opening a file it guards is the test.
fn full_disk_access() -> bool {
	dirs::home_dir().is_some_and(|home| std::fs::File::open(home.join(TCC_DATABASE)).is_ok())
}

#[cfg(test)]
mod tests {
	use super::*;

	fn action(json: &str) -> Action {
		serde_json::from_str(json).unwrap()
	}

	#[test]
	fn actions_parse_from_settings_json() {
		assert!(matches!(
			action(r#"{"op":"request","permission":"default_browser"}"#),
			Action::Request {
				permission: Permission::DefaultBrowser
			}
		));
		assert!(matches!(
			action(r#"{"op":"open_settings","permission":"full_disk_access"}"#),
			Action::OpenSettings {
				permission: Permission::FullDiskAccess
			}
		));
		assert!(matches!(
			action(r#"{"op":"forget_site","origin":"https://example.com"}"#),
			Action::ForgetSite { origin } if origin == "https://example.com"
		));
		assert!(matches!(action(r#"{"op":"refresh"}"#), Action::Refresh));
	}

	#[test]
	fn site_kinds_map_to_their_macos_permission() {
		assert_eq!(Permission::from(Kind::Camera), Permission::Camera);
		assert_eq!(Permission::from(Kind::Microphone), Permission::Microphone);
		assert_eq!(Permission::from(Kind::Location), Permission::Location);
	}
}
