//! Injects WKUIDelegate methods for JavaScript alert/confirm/prompt dialogs
//! into wry's delegate class at runtime via `class_addMethod`, and replaces
//! the file-chooser delegate (`runOpenPanelWithParameters:`) so MCP can
//! answer it programmatically.
//!
//! WebKit's `CompletionHandlerCallChecker` aborts the process via a CFRunLoop
//! observer if the completion handler isn't invoked before the delegate method
//! returns. We show a native NSAlert modal synchronously (its own run loop
//! spin), then call the completion handler before returning. This satisfies
//! the checker while still presenting real UI to the user.
//!
//! # MCP arming
//!
//! `browser_handle_dialog` arms [`arm_dialogs`]: the next N dialogs are
//! answered directly (no popup). `browser_upload_file` arms [`arm_upload`]:
//! the next file chooser is answered with the given paths instead of showing
//! an NSOpenPanel. An armed answer is used once, and only by a page an agent
//! acted on within the last [`ARMED_FOR`]: one left over from a click that
//! opened nothing must not answer a dialog the user brings up later.

use std::collections::HashMap;
use std::ffi::CStr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{msg_send, sel};
use objc2_foundation::NSString;

/// Dialog type surfaced to the main event loop.
#[derive(Debug, Clone)]
pub enum DialogType {
	Alert,
	Confirm,
	Prompt,
}

/// Info sent through AppEvent (Send-safe, no raw pointers).
#[derive(Debug, Clone)]
pub struct DialogInfo {
	pub tab_id: usize,
	pub dialog_type: DialogType,
	pub message: String,
}

/// Callback type: receives DialogInfo when a dialog fires.
type DialogCallback = Box<dyn Fn(DialogInfo) + Send>;

// Global registry: WKWebView pointer → (tab_id, callback)
static REGISTRY: OnceLock<Mutex<HashMap<usize, (usize, DialogCallback)>>> = OnceLock::new();

/// Auto-answer policy armed by MCP `browser_handle_dialog`.
#[derive(Debug, Clone)]
struct DialogPolicy {
	accept: bool,
	prompt_text: Option<String>,
	remaining: u32,
}

static POLICY: Mutex<Option<(DialogPolicy, Instant)>> = Mutex::new(None);
static UPLOAD: Mutex<Vec<ArmedUpload>> = Mutex::new(Vec::new());

/// Files armed by MCP `browser_upload_file`, waiting for a file chooser.
struct ArmedUpload {
	/// `None`: the chooser of any tab an agent is working in.
	tab_id: Option<usize>,
	paths: Vec<String>,
	armed_at: Instant,
}

/// How long after an agent's last command a tab's dialogs count as the agent's,
/// and how long an answer waits for its dialog: one that never came must not
/// say yes to the next, asked by another page about something else.
const ARMED_FOR: Duration = Duration::from_secs(60);

/// Tabs agents acted on lately, with when.
static AGENT_TABS: Mutex<Vec<(usize, Instant)>> = Mutex::new(Vec::new());

/// Note that an agent just sent a command to this tab.
pub fn agent_acted(tab_id: usize) {
	let mut tabs = AGENT_TABS.lock().unwrap();
	tabs.retain(|(id, at)| *id != tab_id && at.elapsed() < ARMED_FOR);
	tabs.push((tab_id, Instant::now()));
}

/// A tab that an agent's page opened is the agent's too: what it armed may be
/// for a dialog of the new page.
pub fn opened_from(tab_id: usize, source: Option<usize>) {
	if source.is_some_and(is_agents_tab) {
		agent_acted(tab_id);
	}
}

fn is_agents_tab(tab_id: usize) -> bool {
	let tabs = AGENT_TABS.lock().unwrap();
	tabs.iter().any(|(id, at)| *id == tab_id && at.elapsed() < ARMED_FOR)
}

fn is_agents_page(webview: usize) -> bool {
	let tab_id = registry().lock().unwrap().get(&webview).map(|(id, _)| *id);
	tab_id.is_some_and(is_agents_tab)
}

/// Original wry IMP for runOpenPanelWithParameters:, called when no upload
/// is armed (shows the real NSOpenPanel to the user).
static ORIG_OPEN_PANEL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

type OpenPanelImp =
	extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject, *mut AnyObject, *mut AnyObject);

/// Arm auto-answering for the next `count` JS dialogs.
pub fn arm_dialogs(accept: bool, prompt_text: Option<String>, count: u32) {
	let policy = DialogPolicy {
		accept,
		prompt_text,
		remaining: count.max(1),
	};
	*POLICY.lock().unwrap() = Some((policy, Instant::now()));
}

/// Consume one armed dialog answer, if there is one for this page.
fn take_policy(webview: usize) -> Option<DialogPolicy> {
	if !is_agents_page(webview) {
		return None;
	}
	let mut guard = POLICY.lock().unwrap();
	let (policy, armed_at) = guard.as_mut()?;
	if armed_at.elapsed() >= ARMED_FOR {
		*guard = None;
		return None;
	}
	let out = policy.clone();
	policy.remaining -= 1;
	if policy.remaining == 0 {
		*guard = None;
	}
	Some(out)
}

/// Arm the next file chooser of any tab an agent is working in with these paths (one-shot).
pub fn arm_upload(paths: Vec<String>) {
	arm_upload_for(None, paths);
}

/// Arm the next file chooser of this tab only, so agents in other tabs keep their own files.
pub fn arm_upload_in(tab_id: usize, paths: Vec<String>) {
	arm_upload_for(Some(tab_id), paths);
}

fn arm_upload_for(tab_id: Option<usize>, paths: Vec<String>) {
	let mut uploads = UPLOAD.lock().unwrap();
	uploads.retain(|upload| upload.tab_id != tab_id && upload.armed_at.elapsed() < ARMED_FOR);
	uploads.push(ArmedUpload {
		tab_id,
		paths,
		armed_at: Instant::now(),
	});
}

fn take_upload(webview: usize) -> Option<Vec<String>> {
	let tab_id = registry().lock().unwrap().get(&webview).map(|(id, _)| *id)?;
	if !is_agents_tab(tab_id) {
		return None;
	}
	let mut uploads = UPLOAD.lock().unwrap();
	uploads.retain(|upload| upload.armed_at.elapsed() < ARMED_FOR);
	let found = uploads
		.iter()
		.position(|upload| upload.tab_id == Some(tab_id))
		.or_else(|| uploads.iter().position(|upload| upload.tab_id.is_none()))?;
	Some(uploads.remove(found).paths)
}

fn registry() -> &'static Mutex<HashMap<usize, (usize, DialogCallback)>> {
	REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Register a dialog callback for a WKWebView.
pub fn register(ptr: usize, tab_id: usize, callback: impl Fn(DialogInfo) + Send + 'static) {
	tracing::debug!(ptr, tab_id, "Registering dialog callback");
	registry().lock().unwrap().insert(ptr, (tab_id, Box::new(callback)));
}

/// Remove the callback for a WKWebView that is being destroyed.
pub fn unregister(ptr: usize) {
	registry().lock().unwrap().remove(&ptr);
}

/// Inject UI delegate methods by getting the delegate class from a WebView instance.
pub fn inject_from_webview(webview_ptr: usize) {
	static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

	if DONE.load(std::sync::atomic::Ordering::SeqCst) {
		return;
	}

	tracing::debug!(ptr = webview_ptr, "Injecting JS dialog delegate methods");

	unsafe {
		let wv: *mut AnyObject = webview_ptr as *mut AnyObject;
		let delegate: *mut AnyObject = msg_send![wv, UIDelegate];

		if delegate.is_null() {
			tracing::debug!("UIDelegate is null — cannot inject dialog methods");
			return;
		}

		let delegate_class: *const AnyClass = msg_send![delegate, class];
		let name = (*delegate_class).name();
		tracing::debug!(?name, "UI delegate class for dialog injection");

		// Alert: webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:
		let types = c"v@:@@@@";
		objc2::ffi::class_addMethod(
			delegate_class as *mut _,
			sel!(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:),
			std::mem::transmute::<
				extern "C-unwind" fn(
					*mut AnyObject,
					Sel,
					*mut AnyObject,
					*mut AnyObject,
					*mut AnyObject,
					*mut AnyObject,
				),
				unsafe extern "C-unwind" fn(),
			>(handle_alert),
			types.as_ptr(),
		);

		// Confirm
		objc2::ffi::class_addMethod(
			delegate_class as *mut _,
			sel!(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:),
			std::mem::transmute::<
				extern "C-unwind" fn(
					*mut AnyObject,
					Sel,
					*mut AnyObject,
					*mut AnyObject,
					*mut AnyObject,
					*mut AnyObject,
				),
				unsafe extern "C-unwind" fn(),
			>(handle_confirm),
			types.as_ptr(),
		);

		// Prompt: extra defaultText arg → "v@:@@@@@"
		let prompt_types = c"v@:@@@@@";
		objc2::ffi::class_addMethod(
			delegate_class as *mut _,
			sel!(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:),
			std::mem::transmute::<
				extern "C-unwind" fn(
					*mut AnyObject,
					Sel,
					*mut AnyObject,
					*mut AnyObject,
					*mut AnyObject,
					*mut AnyObject,
					*mut AnyObject,
				),
				unsafe extern "C-unwind" fn(),
			>(handle_prompt),
			prompt_types.as_ptr(),
		);

		// File chooser: wry already implements this method, so addMethod
		// would no-op. Replace it, keep the original IMP as fallback —
		// un-armed choosers still show wry's real NSOpenPanel.
		let orig = objc2::ffi::class_replaceMethod(
			delegate_class as *mut _,
			sel!(webView:runOpenPanelWithParameters:initiatedByFrame:completionHandler:),
			std::mem::transmute::<OpenPanelImp, unsafe extern "C-unwind" fn()>(handle_open_panel),
			types.as_ptr(),
		);
		ORIG_OPEN_PANEL.store(orig.map_or(0, |imp| imp as usize), std::sync::atomic::Ordering::SeqCst);

		// WebKit records which methods a delegate has when it is set, and wry set
		// this view's before the class gained these.
		let _: () = msg_send![wv, setUIDelegate: delegate];

		tracing::debug!("JS dialog delegate methods injected");
		DONE.store(true, std::sync::atomic::Ordering::SeqCst);
	}
}

extern "C-unwind" fn handle_open_panel(
	delegate: *mut AnyObject,
	sel: Sel,
	webview: *mut AnyObject,
	params: *mut AnyObject,
	frame: *mut AnyObject,
	completion_handler: *mut AnyObject,
) {
	if let Some(paths) = take_upload(webview as usize) {
		tracing::info!(count = paths.len(), "Answering file chooser with armed upload paths");
		unsafe {
			let arr: *mut AnyObject = msg_send![objc2::class!(NSMutableArray), array];
			for path in &paths {
				let Ok(c_path) = std::ffi::CString::new(path.as_str()) else {
					continue;
				};
				let ns: *mut AnyObject = msg_send![
					objc2::class!(NSString),
					stringWithUTF8String: c_path.as_ptr()
				];
				let url: *mut AnyObject = msg_send![objc2::class!(NSURL), fileURLWithPath: ns];
				let _: () = msg_send![arr, addObject: url];
			}
			let block = completion_handler as *const block2::Block<dyn Fn(*mut AnyObject)>;
			(*block).call((arr,));
		}
		return;
	}

	// No armed upload → defer to wry's original NSOpenPanel implementation.
	let orig = ORIG_OPEN_PANEL.load(std::sync::atomic::Ordering::SeqCst);
	if orig != 0 {
		unsafe {
			let f: OpenPanelImp = std::mem::transmute(orig);
			f(delegate, sel, webview, params, frame, completion_handler);
		}
	} else {
		// Should not happen (wry defines the method) — cancel cleanly rather
		// than leaving the completion handler uncalled (SIGABRT).
		unsafe {
			let block = completion_handler as *const block2::Block<dyn Fn(*mut AnyObject)>;
			(*block).call((std::ptr::null_mut(),));
		}
	}
}

fn nsstring_to_string(ns: *mut AnyObject) -> String {
	if ns.is_null() {
		return String::new();
	}
	unsafe {
		let bytes: *const u8 = msg_send![&*ns, UTF8String];
		if bytes.is_null() {
			String::new()
		} else {
			CStr::from_ptr(bytes.cast()).to_string_lossy().into_owned()
		}
	}
}

/// A native alert for a page's dialog. The site is the title and its text the
/// message, so a page cannot pass its words off as the browser's.
unsafe fn page_alert(
	mtm: objc2::MainThreadMarker,
	frame: *mut AnyObject,
	message: *mut AnyObject,
) -> objc2::rc::Retained<objc2_app_kit::NSAlert> {
	let host = if frame.is_null() {
		String::new()
	} else {
		let origin: *mut AnyObject = msg_send![frame, securityOrigin];
		let host: *mut AnyObject = msg_send![origin, host];
		nsstring_to_string(host)
	};
	let title = if host.is_empty() {
		"This page says".to_string()
	} else {
		format!("{host} says")
	};
	let alert = objc2_app_kit::NSAlert::new(mtm);
	alert.setMessageText(&NSString::from_str(&title));
	if !message.is_null() {
		alert.setInformativeText(&*(message as *const NSString));
	}
	alert
}

/// Notify the registered callback (best-effort, no panic on poison).
fn notify(webview: *mut AnyObject, dialog_type: DialogType, message: String) {
	let ptr = webview as usize;
	if let Ok(guard) = registry().lock() {
		if let Some((tab_id, cb)) = guard.get(&ptr) {
			cb(DialogInfo {
				tab_id: *tab_id,
				dialog_type,
				message,
			});
		}
	}
}

extern "C-unwind" fn handle_alert(
	_delegate: *mut AnyObject,
	_sel: Sel,
	webview: *mut AnyObject,
	message: *mut AnyObject,
	frame: *mut AnyObject,
	completion_handler: *mut AnyObject,
) {
	let msg = nsstring_to_string(message);
	tracing::debug!(ptr = webview as usize, %msg, "JS alert dialog");
	// MCP-armed: acknowledge without showing a popup.
	if take_policy(webview as usize).is_some() {
		unsafe {
			let block = completion_handler as *const block2::Block<dyn Fn()>;
			(*block).call(());
		}
		notify(webview, DialogType::Alert, msg);
		return;
	}
	unsafe {
		// Show native dialog (synchronous — its own run loop spin satisfies
		// CompletionHandlerCallChecker before we call the block).
		let mtm = objc2::MainThreadMarker::new_unchecked();
		page_alert(mtm, frame, message).runModal();

		let block = completion_handler as *const block2::Block<dyn Fn()>;
		(*block).call(());
	}
	notify(webview, DialogType::Alert, msg);
}

extern "C-unwind" fn handle_confirm(
	_delegate: *mut AnyObject,
	_sel: Sel,
	webview: *mut AnyObject,
	message: *mut AnyObject,
	frame: *mut AnyObject,
	completion_handler: *mut AnyObject,
) {
	let msg = nsstring_to_string(message);
	tracing::debug!(ptr = webview as usize, %msg, "JS confirm dialog");
	let accepted = if let Some(policy) = take_policy(webview as usize) {
		// MCP-armed: answer without showing a popup.
		policy.accept
	} else {
		unsafe {
			let mtm = objc2::MainThreadMarker::new_unchecked();
			let alert = page_alert(mtm, frame, message);
			alert.addButtonWithTitle(objc2_foundation::ns_string!("OK"));
			alert.addButtonWithTitle(objc2_foundation::ns_string!("Cancel"));
			alert.runModal() == objc2_app_kit::NSAlertFirstButtonReturn
		}
	};
	unsafe {
		let block = completion_handler as *const block2::Block<dyn Fn(objc2::runtime::Bool)>;
		(*block).call((if accepted {
			objc2::runtime::Bool::YES
		} else {
			objc2::runtime::Bool::NO
		},));
	}
	notify(webview, DialogType::Confirm, msg);
}

extern "C-unwind" fn handle_prompt(
	_delegate: *mut AnyObject,
	_sel: Sel,
	webview: *mut AnyObject,
	prompt: *mut AnyObject,
	default_text: *mut AnyObject,
	page_frame: *mut AnyObject,
	completion_handler: *mut AnyObject,
) {
	let msg = nsstring_to_string(prompt);
	let default = nsstring_to_string(default_text);
	tracing::debug!(ptr = webview as usize, %msg, %default, "JS prompt dialog");
	let result: Option<String> = if let Some(policy) = take_policy(webview as usize) {
		// MCP-armed: answer without showing a popup. Accept uses the armed
		// text (falling back to the page's default), dismiss returns nil.
		if policy.accept {
			Some(policy.prompt_text.unwrap_or(default.clone()))
		} else {
			None
		}
	} else {
		unsafe {
			use objc2_app_kit::NSTextField;
			use objc2_foundation::{NSPoint, NSRect, NSSize};
			let mtm = objc2::MainThreadMarker::new_unchecked();
			let alert = page_alert(mtm, page_frame, prompt);
			alert.addButtonWithTitle(objc2_foundation::ns_string!("OK"));
			alert.addButtonWithTitle(objc2_foundation::ns_string!("Cancel"));

			// Text input field
			let frame = NSRect {
				origin: NSPoint { x: 0.0, y: 0.0 },
				size: NSSize {
					width: 300.0,
					height: 24.0,
				},
			};
			let field = NSTextField::initWithFrame(mtm.alloc::<NSTextField>(), frame);
			if !default_text.is_null() {
				field.setStringValue(&*(default_text as *const NSString));
			}
			alert.setAccessoryView(Some(&field));
			// Ready to type into, as in Safari.
			alert.window().setInitialFirstResponder(Some(&field));

			if alert.runModal() == objc2_app_kit::NSAlertFirstButtonReturn {
				Some(field.stringValue().to_string())
			} else {
				None
			}
		}
	};
	unsafe {
		let block = completion_handler as *const block2::Block<dyn Fn(*mut AnyObject)>;
		match result {
			Some(text) => {
				let ns = NSString::from_str(&text);
				(*block).call((objc2::rc::Retained::as_ptr(&ns) as *mut AnyObject,));
			}
			None => (*block).call((std::ptr::null_mut(),)),
		}
	}
	notify(webview, DialogType::Prompt, msg);
}

#[cfg(test)]
mod tests {
	use super::*;

	/// One test: the armed answers are process-wide.
	#[test]
	fn armed_answers_go_only_to_a_page_an_agent_is_working_in() {
		let (user_page, agent_page) = (0xA1, 0xA2);
		register(user_page, 9_000_001, |_| {});
		register(agent_page, 9_000_002, |_| {});
		arm_upload(vec!["/tmp/report.pdf".into()]);
		arm_dialogs(true, None, 1);
		assert!(take_upload(agent_page).is_none(), "no agent acted there yet");
		agent_acted(9_000_002);
		assert!(take_upload(user_page).is_none() && take_policy(user_page).is_none());
		assert_eq!(take_upload(agent_page).unwrap(), ["/tmp/report.pdf"]);
		assert!(take_policy(agent_page).unwrap().accept);
		assert!(
			take_upload(agent_page).is_none() && take_policy(agent_page).is_none(),
			"used once"
		);
		let long_ago = Instant::now().checked_sub(ARMED_FOR).unwrap();
		arm_upload(vec!["/tmp/old.pdf".into()]);
		arm_dialogs(true, None, 2);
		UPLOAD
			.lock()
			.unwrap()
			.iter_mut()
			.find(|upload| upload.tab_id.is_none())
			.unwrap()
			.armed_at = long_ago;
		POLICY.lock().unwrap().as_mut().unwrap().1 = long_ago;
		assert!(
			take_upload(agent_page).is_none() && take_policy(agent_page).is_none(),
			"its dialog never came"
		);
		let popup = 0xA3;
		register(popup, 9_000_003, |_| {});
		arm_dialogs(true, None, 1);
		opened_from(9_000_003, None);
		opened_from(9_000_003, Some(9_000_001));
		assert!(take_policy(popup).is_none(), "the user's page opened it");
		opened_from(9_000_003, Some(9_000_002));
		assert!(take_policy(popup).is_some(), "the agent's page opened it");
		let other_page = 0xA4;
		register(other_page, 9_000_004, |_| {});
		agent_acted(9_000_002);
		agent_acted(9_000_004);
		arm_upload_in(9_000_002, vec!["/tmp/mine.png".into()]);
		assert!(take_upload(other_page).is_none(), "armed for another tab");
		arm_upload_in(9_000_004, vec!["/tmp/theirs.png".into()]);
		assert_eq!(take_upload(agent_page).unwrap(), ["/tmp/mine.png"], "not replaced");
		assert_eq!(take_upload(other_page).unwrap(), ["/tmp/theirs.png"]);
		arm_upload(vec!["/tmp/any.png".into()]);
		assert_eq!(take_upload(other_page).unwrap(), ["/tmp/any.png"]);
		unregister(other_page);
		unregister(popup);
		unregister(user_page);
		unregister(agent_page);
	}
}
