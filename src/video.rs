//! Main-thread bridge to the tab-scoped AVFoundation recorder.
use block2::{Block, RcBlock};
use objc2::{rc::Retained, runtime::AnyObject};
use std::{cell::RefCell, ffi::CStr, os::raw::c_char};
use tokio::sync::oneshot;
use wry::WebViewExtMacOS;

extern "C" {
	fn octoweb_record_video(view: *const AnyObject, fps: u32, reply: &Block<dyn Fn(i32, *const c_char) -> i32>);
	fn octoweb_cancel_video();
}

pub fn cancel() {
	unsafe { octoweb_cancel_video() };
}

pub fn record(wv: &wry::WebView, tab_id: usize, fps: Option<u32>, response: oneshot::Sender<Result<String, String>>) {
	let tx = RefCell::new(Some(response));
	let callback = RcBlock::new(move |success: i32, message: *const c_char| -> i32 {
		let reply = if message.is_null() {
			Err("No response from video recorder".into())
		} else if success != 0 && fps.is_some() {
			Ok(serde_json::json!({ "tab_id": tab_id, "state": "recording" }).to_string())
		} else {
			let text = unsafe { CStr::from_ptr(message) }.to_string_lossy().into_owned();
			if success != 0 {
				Ok(text)
			} else {
				Err(text)
			}
		};
		tx.take().is_some_and(|tx| tx.send(reply).is_ok()) as i32
	});
	unsafe { octoweb_record_video(Retained::as_ptr(&wv.webview()).cast(), fps.unwrap_or(0), &callback) };
}
