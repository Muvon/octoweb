//! True async JS evaluation for WKWebView — awaits Promises.
//!
//! wry's `evaluate_script_with_callback` uses `evaluateJavaScript:`, which
//! hands the *Promise object* to the completion handler (unserialisable →
//! empty result) instead of awaiting it. WebKit's `callAsyncJavaScript:`
//! wraps the script in an async function and resolves a returned promise
//! before invoking the completion handler — exactly what the actionability
//! harness (dom_actions.rs), `browser_wait`, and the navigate readiness
//! probe need.
//!
//! Runs in the page content world (`WKContentWorld.pageWorld`) because the
//! scripts touch page-world state (`__octoweb_refs`, the observability
//! buffers, page JS itself).

use objc2::msg_send;
use objc2::runtime::AnyObject;
use wry::WebViewExtMacOS;

/// JSON that Rust can parse. Text cut in the middle of an emoji keeps half a
/// surrogate pair, which `JSON.stringify` writes as an escape serde refuses.
/// Scripts run here call it too, for JSON they put inside a string. A declaration, so
/// that it can follow the script, whose errors then keep their line and column.
/// `this[k]` is the value before any `toJSON`: old libraries give arrays one that
/// returns text. A BigInt has no JSON of its own, so there the page's `toJSON` is all there is.
const TO_JSON_JS: &str = "function __octoweb_json(v) { return JSON.stringify(v, function (k, x) { var raw = this[k]; if ((typeof raw !== 'object' && typeof raw !== 'bigint') || Array.isArray(raw)) x = raw; return typeof x === 'string' && x.toWellFormed ? x.toWellFormed() : x; }); }";

/// The body of the async function that runs `expr`.
fn function_body(expr: &str) -> String {
	// Parenthesised on the same line as `await` — prevents ASI from
	// turning `await\nnew Promise(...)` into `await;`.
	format!("const __octoweb_v = await ({expr});\nreturn __octoweb_v === undefined ? undefined : __octoweb_json(__octoweb_v);\n{TO_JSON_JS}")
}

/// Evaluate `expr` (a JS *expression*; promises are awaited) in the tab's
/// main frame. The callback receives the JSON-encoded result — same
/// encoding wry produces (strings arrive quoted) — or an error message.
/// Must be called on the main thread (WebView is main-thread-only).
pub fn eval_async_expr(webview: &wry::WebView, expr: &str, callback: impl Fn(Result<String, String>) + 'static) {
	let wk = webview.webview();
	eval_async_expr_ptr(objc2::rc::Retained::as_ptr(&wk) as *mut AnyObject, expr, callback);
}

/// [`eval_async_expr`] on a raw WKWebView pointer — for continuations that
/// run after the borrowed `wry::WebView` is out of scope (native action
/// chains: locate → trusted event → effect probe). The caller must keep the
/// view retained until the callback fires.
pub fn eval_async_expr_ptr(wk: *mut AnyObject, expr: &str, callback: impl Fn(Result<String, String>) + 'static) {
	// Serialised in the page: NSJSONSerialization throws an uncaught ObjC
	// exception (app abort) on NaN/Infinity, where JSON.stringify writes null.
	// undefined stays undefined so the callback still sees an empty result.
	let body = function_body(expr);

	let handler = block2::RcBlock::new(move |result: *mut AnyObject, error: *mut AnyObject| {
		if !error.is_null() {
			callback(Err(unsafe { describe_error(error) }));
			return;
		}
		if result.is_null() {
			// Script resolved to undefined/null.
			callback(Ok(String::new()));
			return;
		}
		let is_string: bool = unsafe { msg_send![&*result, isKindOfClass: objc2::class!(NSString)] };
		match is_string.then(|| unsafe { ns_string(result) }).flatten() {
			Some(s) => callback(Ok(s)),
			None => callback(Err("result not JSON-serialisable".into())),
		}
	});

	unsafe {
		let ns_body = objc2_foundation::NSString::from_str(&body);
		let world: *mut AnyObject = msg_send![objc2::class!(WKContentWorld), pageWorld];
		let nil_args: *const AnyObject = std::ptr::null();
		let nil_frame: *const AnyObject = std::ptr::null();
		let _: () = msg_send![
			&*wk,
			callAsyncJavaScript: &*ns_body,
			arguments: nil_args,
			inFrame: nil_frame,
			inContentWorld: world,
			completionHandler: &*handler
		];
	}
}

/// Read an NSString field of an ObjC object as a Rust String (None if nil).
unsafe fn ns_string(obj: *mut AnyObject) -> Option<String> {
	if obj.is_null() {
		return None;
	}
	let bytes: *const u8 = msg_send![&*obj, UTF8String];
	if bytes.is_null() {
		return None;
	}
	Some(std::ffi::CStr::from_ptr(bytes.cast()).to_string_lossy().into_owned())
}

/// Turn a WKError into the message the AI needs. `localizedDescription` is
/// always the useless "A JavaScript exception occurred"; the real exception
/// text, line and column live in `userInfo` (WKJavaScriptExceptionMessage &
/// friends). Surfacing them turns four blind retries into one fix.
unsafe fn describe_error(error: *mut AnyObject) -> String {
	let user_info: *mut AnyObject = msg_send![&*error, userInfo];
	let field = |key: &str| -> Option<*mut AnyObject> {
		if user_info.is_null() {
			return None;
		}
		let k = objc2_foundation::NSString::from_str(key);
		let v: *mut AnyObject = msg_send![&*user_info, objectForKey: &*k];
		(!v.is_null()).then_some(v)
	};
	if let Some(msg) = field("WKJavaScriptExceptionMessage").and_then(|m| ns_string(m)) {
		let line: isize = field("WKJavaScriptExceptionLineNumber")
			.map(|n| msg_send![&*n, integerValue])
			.unwrap_or(0);
		let col: isize = field("WKJavaScriptExceptionColumnNumber")
			.map(|n| msg_send![&*n, integerValue])
			.unwrap_or(0);
		return if line > 0 {
			format!("{msg} (line {line}:{col})")
		} else {
			msg
		};
	}
	let desc: *mut AnyObject = msg_send![&*error, localizedDescription];
	ns_string(desc).unwrap_or_else(|| "JS evaluation failed".to_string())
}

#[cfg(test)]
mod tests {
	#[test]
	fn text_cut_inside_an_emoji_stays_readable() {
		// 'a' and the first half of an emoji, as a value and inside JSON a script built.
		let source = format!(
			"{}const cut = 'a😀'.slice(0, 2);
			process.stdout.write(__octoweb_json([cut, __octoweb_json({{ cut: cut }})]));",
			super::TO_JSON_JS
		);
		let Some(out) = crate::a2ui_js::run_node("half_emoji", &source, &[]) else {
			return;
		};
		assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
		let [value, inner]: [String; 2] = serde_json::from_slice(&out.stdout).unwrap();
		assert_eq!(value, "a\u{FFFD}");
		let inner: serde_json::Value = serde_json::from_str(&inner).unwrap();
		assert_eq!(inner["cut"], "a\u{FFFD}");
	}

	#[test]
	fn a_page_to_json_does_not_change_what_is_read() {
		let source = format!(
			"Array.prototype.toJSON = function () {{ return '[array]'; }};
			String.prototype.toJSON = function () {{ return '\"' + this + '\"'; }};
			BigInt.prototype.toJSON = function () {{ return this.toString(); }};
			{}
			process.stdout.write(__octoweb_json({{ list: ['a', new String('b')], when: new Date(0), big: 10n }}));",
			super::TO_JSON_JS
		);
		let Some(out) = crate::a2ui_js::run_node("to_json", &source, &[]) else {
			return;
		};
		assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
		let read: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
		assert_eq!(read["list"][0], "a");
		assert_eq!(read["when"], "1970-01-01T00:00:00.000Z");
		assert_eq!(read["big"], "10");
	}

	#[test]
	fn a_script_starts_on_the_first_line_and_can_call_the_helper() {
		let body = super::function_body("__octoweb_json([1])");
		assert!(body.starts_with("const __octoweb_v = await (__octoweb_json([1]));\n"));
		let source = format!(
			"const run = Object.getPrototypeOf(async function () {{}}).constructor;
			new run({})().then(function (out) {{ process.stdout.write(out); }});",
			serde_json::to_string(&body).unwrap()
		);
		let Some(out) = crate::a2ui_js::run_node("function_body", &source, &[]) else {
			return;
		};
		assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
		assert_eq!(String::from_utf8_lossy(&out.stdout), r#""[1]""#);
	}
}
