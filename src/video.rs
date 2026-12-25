//! Main-thread bridge to the tab-scoped AVFoundation recorder.
use crate::mcp::output::{TabRef, VideoClip};
use crate::mcp::Reply;
use block2::{Block, RcBlock};
use objc2::{rc::Retained, runtime::AnyObject};
use std::{cell::RefCell, ffi::CStr, os::raw::c_char};
use wry::WebViewExtMacOS;

extern "C" {
	fn octoweb_record_video(view: *const AnyObject, fps: u32, reply: &Block<dyn Fn(i32, *const c_char) -> i32>);
	fn octoweb_cancel_video();
}

pub fn cancel() {
	unsafe { octoweb_cancel_video() };
}

/// Begin recording. Answered after the first frame.
pub fn start(wv: &wry::WebView, tab_id: usize, fps: u32, response: Reply<TabRef>) {
	call(wv, fps, response, move |_| Ok(TabRef { tab_id }));
}

/// Finish the recording. A clip nobody can receive any more is deleted.
pub fn stop(wv: &wry::WebView, response: Reply<VideoClip>) {
	call(wv, STOP, response, |clip| {
		serde_json::from_str(clip).map_err(|e| format!("Unreadable recorder result: {e}"))
	});
}

/// The frame rate that tells the recorder to finish instead of begin.
const STOP: u32 = 0;

fn call<T: 'static>(
	wv: &wry::WebView,
	fps: u32,
	response: Reply<T>,
	read: impl Fn(&str) -> Result<T, String> + 'static,
) {
	let tx = RefCell::new(Some(response));
	let callback = RcBlock::new(move |success: i32, message: *const c_char| -> i32 {
		let reply = if message.is_null() {
			Err("No response from video recorder".into())
		} else {
			let text = unsafe { CStr::from_ptr(message) }.to_string_lossy();
			if success != 0 {
				read(&text)
			} else {
				Err(text.into_owned())
			}
		};
		tx.take().is_some_and(|tx| tx.send(reply).is_ok()) as i32
	});
	unsafe { octoweb_record_video(Retained::as_ptr(&wv.webview()).cast(), fps, &callback) };
}
