//! Play only movie artifacts belonging to the assistant's sandbox, without exposing file URLs to JS.
use std::path::{Path, PathBuf};

use objc2::runtime::AnyObject;
use objc2_foundation::NSString;
use wry::WebViewExtMacOS;

extern "C" {
	fn octoweb_play_movie(view: *const AnyObject, path: &NSString, x: f64, y: f64);
	fn octoweb_close_movie();
}

fn movie_path(root: &Path, target: &str) -> Option<PathBuf> {
	let root = root.canonicalize().ok()?;
	let path = root.join(target).canonicalize().ok()?;
	let ext = path.extension()?.to_str()?;
	(path.starts_with(root) && path.is_file() && ["mp4", "mov", "m4v"].iter().any(|e| ext.eq_ignore_ascii_case(e)))
		.then_some(path)
}

pub fn play(view: &wry::WebView, root: &Path, target: &str, x: f64, y: f64) -> bool {
	let Some(path) = movie_path(root, target) else {
		return false;
	};
	let Some(path) = path.to_str() else { return false };
	unsafe {
		octoweb_play_movie(
			objc2::rc::Retained::as_ptr(&view.webview()).cast(),
			&NSString::from_str(path),
			x.clamp(0., 1.),
			y.clamp(0., 1.),
		)
	};
	true
}

pub fn close() {
	unsafe { octoweb_close_movie() };
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn resolves_local_movies_only_inside_the_session_root() {
		let dir = std::env::temp_dir().join(format!(
			"sidebar-video-{:x}",
			u128::from_ne_bytes(crate::workspace::random_bytes16())
		));
		let root = dir.join("session");
		std::fs::create_dir_all(&root).unwrap();
		let clip = root.join("demo clip.MP4");
		std::fs::write(&clip, []).unwrap();
		std::fs::write(dir.join("outside.mp4"), []).unwrap();
		std::fs::write(root.join("notes"), []).unwrap();
		std::os::unix::fs::symlink(dir.join("outside.mp4"), root.join("link.mp4")).unwrap();
		for path in ["demo clip.MP4", clip.to_str().unwrap()] {
			assert_eq!(movie_path(&root, path), Some(clip.canonicalize().unwrap()));
		}
		for path in ["../outside.mp4", "link.mp4", "notes", "missing.mp4"] {
			assert_eq!(movie_path(&root, path), None);
		}
		std::fs::remove_dir_all(dir).unwrap();
	}
}
