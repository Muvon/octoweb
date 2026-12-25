//! WebView helper utilities: injected scripts, favicon cache, overlay data.

use std::collections::HashMap;

use wry::http::Response;

use crate::browser;

/// Copy UTF-8 text to the macOS general pasteboard.
pub fn copy_text_to_pasteboard(text: &str) -> bool {
	use objc2::runtime::AnyObject;
	use objc2::{class, msg_send};
	use objc2_foundation::{NSArray, NSString};

	unsafe {
		let pasteboard: *mut AnyObject = msg_send![class!(NSPasteboard), generalPasteboard];
		let _: () = msg_send![pasteboard, clearContents];
		let text = NSString::from_str(text);
		let objects = NSArray::arrayWithObject(&*text);
		msg_send![pasteboard, writeObjects: &*objects]
	}
}

/// Silence a tab whose WebView is going away. Playback, picture-in-picture
/// and camera/mic otherwise last until WebKit frees the view, and a lingering
/// reference to it kept a closed YouTube tab playing.
pub fn stop_media(wv: &wry::WebView) {
	use objc2::runtime::{AnyObject, Bool, Sel};
	use objc2::{msg_send, sel};
	use wry::WebViewExtMacOS;

	let wk = wv.webview();
	let wk_ptr = objc2::rc::Retained::as_ptr(&wk) as *mut AnyObject;
	// Both are macOS 12+.
	let responds = |s: Sel| -> bool { unsafe { msg_send![wk_ptr, respondsToSelector: s] } };
	let none: Option<&block2::Block<dyn Fn()>> = None;
	unsafe {
		if responds(sel!(setAllMediaPlaybackSuspended:completionHandler:)) {
			let _: () = msg_send![wk_ptr, setAllMediaPlaybackSuspended: Bool::YES, completionHandler: none];
		}
		if responds(sel!(closeAllMediaPresentationsWithCompletionHandler:)) {
			let _: () = msg_send![wk_ptr, closeAllMediaPresentationsWithCompletionHandler: none];
		}
	}
	crate::site_permissions::stop_capture(wk_ptr as usize);
}

/// Reveal a downloaded file in Finder.
pub fn reveal_file_in_finder(path: &str) {
	use objc2_app_kit::NSWorkspace;
	use objc2_foundation::{NSArray, NSString, NSURL};

	let url = NSURL::fileURLWithPath(&NSString::from_str(path));
	let urls = NSArray::arrayWithObject(&*url);
	NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&urls);
}

/// Navigation policy for the right-hand pane pages (notes, mail): each loads
/// its HTML once and never navigates again; its only frames are `about:srcdoc`
/// mail bodies and `blob:` attachment previews. A main-frame back/forward would
/// swap the page for an empty `about:blank`, and the transparent view would
/// then draw nothing yet still cover the page beneath it. The first
/// `about:blank` is the page's own HTML (`loadHTMLString` reports it so).
pub fn pane_navigation_policy() -> impl Fn(String) -> bool {
	let loaded = std::cell::Cell::new(false);
	move |url: String| {
		let allowed = match url.as_str() {
			"about:blank" => !loaded.replace(true),
			"about:srcdoc" => true,
			_ => url.starts_with("blob:"),
		};
		// Debug, not warn: every new iframe asks for its own `about:blank`
		// first, and refusing it is harmless — its srcdoc or blob follows.
		tracing::debug!(url, allowed, "pane navigation");
		allowed
	}
}

/// Source prefix of the `window.ipc` user script wry adds to every WebView
/// (wry `src/wkwebview/mod.rs`, first `w.init` after construction).
const WRY_IPC_SCRIPT_PREFIX: &[u8] = b"Object.defineProperty(window, 'ipc'";

/// Remove wry's `window.ipc` from a tab WebView's pages.
///
/// wry defines it with `Object.defineProperty` defaults — non-configurable and
/// non-writable — in the page's global scope. A page script declaring its own
/// top-level `ipc` (Google Sheets' minified bundle does) then throws "Can't
/// declare global function 'ipc'" and the whole bundle dies. Pages must not see
/// our plumbing: tab-page code posts straight to `webkit.messageHandlers.ipc`,
/// the handler that wrapper called anyway. Must run right after the WebView is
/// built, before its first document exists.
pub fn remove_ipc_global(wv_ptr: usize) {
	use objc2::msg_send;
	use objc2::rc::Retained;
	use objc2::runtime::AnyObject;
	use std::ffi::{c_char, CStr};

	unsafe {
		let wv = wv_ptr as *mut AnyObject;
		let config: *mut AnyObject = msg_send![wv, configuration];
		let ucc: *mut AnyObject = msg_send![config, userContentController];
		let scripts: *mut AnyObject = msg_send![ucc, userScripts];
		let count: usize = msg_send![scripts, count];
		let mut kept: Vec<Retained<AnyObject>> = Vec::with_capacity(count);
		for i in 0..count {
			let script: *mut AnyObject = msg_send![scripts, objectAtIndex: i];
			let source: *mut AnyObject = msg_send![script, source];
			let utf8: *const c_char = msg_send![source, UTF8String];
			if CStr::from_ptr(utf8).to_bytes().starts_with(WRY_IPC_SCRIPT_PREFIX) {
				continue;
			}
			kept.push(Retained::retain(script).expect("WKUserScript is non-null"));
		}
		if kept.len() == count {
			tracing::error!(
				"wry's window.ipc user script not found — pages declaring a global `ipc` \
                 will break; update WRY_IPC_SCRIPT_PREFIX to wry's current source"
			);
			return;
		}
		// Order and injection settings are preserved: the same WKUserScript
		// objects go back in their original sequence.
		let _: () = msg_send![ucc, removeAllUserScripts];
		for script in &kept {
			let _: () = msg_send![ucc, addUserScript: &**script];
		}
	}
}

/// Give pages the real window frame behind `outerWidth`, `outerHeight`,
/// `screenX` and `screenY`.
///
/// WebKit asks the UI delegate's private
/// `_webView:getWindowFrameWithCompletionHandler:` and uses a zero frame when
/// the delegate lacks it, as wry's does. Google Sheets divides `outerWidth` by
/// `innerWidth` to detect browser zoom, so a 0 made it draw its grid canvas at
/// a quarter of the display's resolution.
pub fn expose_window_frame(wv_ptr: usize) {
	use objc2::runtime::{AnyClass, AnyObject, Sel};
	use objc2::{msg_send, sel};

	unsafe {
		let wv = wv_ptr as *mut AnyObject;
		let delegate: *mut AnyObject = msg_send![wv, UIDelegate];
		let class: *const AnyClass = msg_send![delegate, class];
		let added = objc2::ffi::class_addMethod(
			class as *mut _,
			sel!(_webView:getWindowFrameWithCompletionHandler:),
			std::mem::transmute::<
				extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject),
				unsafe extern "C-unwind" fn(),
			>(window_frame),
			c"v@:@@".as_ptr(),
		);
		// WebKit records which methods a delegate has when it is set, and wry
		// set this WebView's before the class gained the method.
		if added.as_bool() {
			let _: () = msg_send![wv, setUIDelegate: delegate];
		}
	}
}

extern "C-unwind" fn window_frame(
	_delegate: *mut objc2::runtime::AnyObject,
	_sel: objc2::runtime::Sel,
	webview: *mut objc2::runtime::AnyObject,
	completion_handler: *mut objc2::runtime::AnyObject,
) {
	use objc2::msg_send;
	use objc2::runtime::AnyObject;
	use objc2_core_foundation::CGRect;

	unsafe {
		let window: *mut AnyObject = msg_send![webview, window];
		// A WebView outside any window (mid-teardown) keeps WebKit's zero frame.
		let frame = if window.is_null() {
			CGRect::ZERO
		} else {
			msg_send![window, frame]
		};
		let block = completion_handler as *const block2::Block<dyn Fn(CGRect)>;
		(*block).call((frame,));
	}
}

/// The pane tabs' shortcuts (Notes, Mail, Calendar), shown after their names
/// and in their tooltips, shared by the three pages. The pane is narrow and
/// badges and buttons come and go, so the header is measured. A shortcut shows
/// whole or not at all: its last key alone reads as a one-key shortcut. The
/// tabs and controls take a row each before the shortcuts are dropped, and
/// again if they still do not fit together.
pub const PANE_KEYS_JS: &str = r#"
  const paneBar = document.getElementById('bar');
  const paneTabs = paneBar.querySelector('.seg');
  // The close button marks the controls' true edge even if their wrapper shrinks.
  const paneLastControl = paneBar.querySelector('#close-btn');
  function paneItemFits(item) {
    const right = paneBar.getBoundingClientRect().right - parseFloat(getComputedStyle(paneBar).paddingRight);
    return item.getBoundingClientRect().right <= right;
  }
  function fitPaneKeys() {
    for (const level of ['full', 'none']) {
      paneBar.setAttribute('data-keys', level);
      paneBar.removeAttribute('data-stacked');
      if (paneItemFits(paneLastControl)) return;
      paneBar.setAttribute('data-stacked', '');
      if (paneItemFits(paneTabs)) return;
    }
  }
  function paneKeys(actions) {
    document.querySelectorAll('.pane-key').forEach(function(el) {
      const action = actions.find(function(a) { return a.id === el.getAttribute('data-action'); });
      const keys = action && Array.isArray(action.keys) ? action.keys : [];
      el.hidden = !keys.length;
      el.querySelector('i').textContent = keys.slice(0, -1).join('');
      el.querySelector('b').textContent = keys.slice(-1).join('');
      const tab = el.parentNode;
      tab.title = tab.firstChild.textContent.trim() + (keys.length ? ' (' + keys.join('') + ')' : '');
    });
    fitPaneKeys();
  }
  new ResizeObserver(fitPaneKeys).observe(paneBar);
  // A badge's count, or a button shown or hidden.
  new MutationObserver(fitPaneKeys).observe(paneBar, { subtree: true, childList: true, characterData: true, attributeFilter: ['hidden'] });
"#;

/// Safari's `window.safari`, injected into every frame at document-start.
///
/// Safari pages have `window.safari`; WKWebView apps don't, even with Safari's
/// user agent. Sites feature-test it to take their WebKit code path: µTorrent
/// Web loads its GUI from http://127.0.0.1 directly instead of fetching it from
/// its https page, which WebKit blocks as mixed content (Chrome and Firefox let
/// loopback through). Every frame, not just the top one: bot checks such as
/// Stripe's hCaptcha run in their own iframe, and a frame whose user agent says
/// Safari but which lacks `window.safari` reads as a disguised browser there.
/// Octoweb has no website push, so that API answers "denied". Configurable, so
/// a page's own `safari` global still declares (see remove_ipc_global for what
/// a frozen global breaks).
pub const SAFARI_PARITY_SCRIPT: &str = r#"
(function () {
  'use strict';
  if ('safari' in window) return;
  var pushDenied = function () { return { permission: 'denied', deviceToken: null }; };
  var remoteNotification = Object.create({
    permission: pushDenied,
    requestPermission: function (url, websitePushID, userInfo, callback) {
      if (typeof callback === 'function') callback(pushDenied());
    }
  }, { [Symbol.toStringTag]: { value: 'SafariRemoteNotification' } });
  Object.defineProperty(window, 'safari', {
    value: { pushNotification: remoteNotification },
    configurable: true,
    writable: true
  });
}());
"#;

/// Page scroll keys (⌃D / ⌃U / ⌃T / ⌃B), called with `down`, `up`, `top` or
/// `bottom`. Sites laid out like an app keep the window still and scroll a panel
/// inside it: the one in the middle of the window moves then.
pub const PAGE_SCROLL: &str = r#"(function(where) {
  var root = document.scrollingElement || document.documentElement;
  function scrolls(el) {
    return el.scrollHeight > el.clientHeight + 1 && /auto|scroll|overlay/.test(getComputedStyle(el).overflowY);
  }
  var fixed = [document.documentElement, document.body].some(function(el) {
    return el && /hidden|clip/.test(getComputedStyle(el).overflowY);
  });
  var target = root;
  if (fixed || root.scrollHeight <= root.clientHeight + 1) {
    var el = document.elementFromPoint(innerWidth / 2, innerHeight / 2);
    while (el && el !== root && !scrolls(el)) el = el.parentElement;
    target = el || root;
  }
  var behavior = matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth';
  if (where === 'top') target.scrollTo({ top: 0, behavior: behavior });
  else if (where === 'bottom') target.scrollTo({ top: target.scrollHeight, behavior: behavior });
  else target.scrollBy({ top: (where === 'up' ? -1 : 1) * target.clientHeight, behavior: behavior });
})"#;

/// Single JS script injected into every tab page at document-start.
///
/// Merges all five former scripts into one IIFE so JavaScriptCore compiles
/// and injects once per page instead of five times. Shared `_ipc` helper
/// deduplicates the native IPC call site. The `load` event
/// listener for page-stats and favicon is merged into a single handler.
///
/// Covers:
///  - Page load stats (PerformanceNavigationTiming)
///  - Favicon fetch → base64 data-URI IPC
///  - SPA URL tracking (pushState / replaceState / popstate)
///  - Audio/video playback state (WeakRef, no MutationObserver)
///  - Find-in-page (CSS Custom Highlight API, zero DOM mutation)
pub const COMBINED_SCRIPT: &str = r#"
(function () {
  'use strict';

  // Shared IPC helper — one call site instead of five. The handler is captured
  // before any page script runs; tab pages get no `window.ipc` global (see
  // remove_ipc_global).
  var _ipcHandler = window.webkit.messageHandlers.ipc;
  function _ipc(obj) { _ipcHandler.postMessage(JSON.stringify(obj)); }

  // Only the recording view has this handler. Never send URLs, text or request bodies.
  function videoEvent(kind) { window.webkit?.messageHandlers?.octowebVideoEvent?.postMessage(kind); }
  videoEvent('navigation');

  // ── Native-function masking ───────────────────────────────────────────────
  // The instrumentation below replaces natives (fetch, XHR, console,
  // addEventListener, History, getUserMedia). Bot deterrents fingerprint that
  // by stringifying them and looking for "[native code]" — a browser that
  // fails the check keeps getting re-challenged even after it solved the
  // puzzle (Hetzner's HeRay proof-of-work behaves that way). Every wrapper
  // registers its original here and reports the original's source instead of
  // its own. Functions we never touched still stringify normally, so page code
  // that parses its own sources (Angular DI, template compilers) is unaffected.
  // ponytail: toString masking only — a probe that compares against a fresh
  // iframe's natives still sees the wrappers. Go deeper only if a site proves
  // it needs it.
  var _origToString = Function.prototype.toString;
  var _native = new WeakMap();
  Function.prototype.toString = function () {
    return _origToString.call(_native.get(this) || this);
  };
  _native.set(Function.prototype.toString, _origToString);
  function _mask(wrapper, orig) {
    try {
      Object.defineProperty(wrapper, 'name', { value: orig.name, configurable: true });
      Object.defineProperty(wrapper, 'length', { value: orig.length, configurable: true });
      _native.set(wrapper, orig);
    } catch (e) {}
    return wrapper;
  }

  // ── Page stats + Favicon ── single load listener combining both tasks ──────
  // Merging two former load listeners cuts event-handler overhead per page.
  window.addEventListener('load', function () {
    var loc = window.location;
    if (loc.protocol !== 'https:' && loc.protocol !== 'http:') return;

    // Page load stats via PerformanceNavigationTiming (delayed 100ms so the
    // browser finalises the navigation timing entry before we read it).
    setTimeout(function () {
      try {
        var entries = performance.getEntriesByType('navigation');
        if (!entries || !entries.length) return;
        var nav = entries[0];
        _ipc({
          type: 'page_info',
          size: nav.transferSize || nav.encodedBodySize || 0,
          time: Math.round(nav.duration || 0)
        });
      } catch (e) {}
    }, 100);

    // Favicon fetch — tries <link rel="icon"> first, falls back to /favicon.ico.
    var domain = loc.hostname;
    if (!domain) return;
    var best = null;
    var links = document.querySelectorAll('link[rel]');
    for (var i = 0; i < links.length; i++) {
      var rel = links[i].rel.toLowerCase();
      if (rel.indexOf('icon') !== -1 && links[i].href) {
        best = links[i].href;
        if (rel === 'icon' || rel === 'shortcut icon') break;
      }
    }
    var faviconUrl = best || (loc.protocol + '//' + loc.host + '/favicon.ico');
    fetch(faviconUrl, { cache: 'force-cache' })
      .then(function (r) { return r.ok ? r.blob() : Promise.reject(); })
      .then(function (blob) {
        return new Promise(function (resolve, reject) {
          var reader = new FileReader();
          reader.onload = function () { resolve(reader.result); };
          reader.onerror = reject;
          reader.readAsDataURL(blob);
        });
      })
      .then(function (dataUri) { _ipc({ type: 'favicon', domain: domain, data: dataUri }); })
      .catch(function () {});
  });

  // ── URL change tracking (SPA pushState / replaceState / popstate / hash) ──
  // Covers all SPA routing strategies:
  //  1. History API (pushState/replaceState) — patched on prototype so frameworks
  //     that cache History.prototype.pushState at import time still hit our hook.
  //  2. popstate — back/forward and history.go().
  //  3. hashchange — hash-based routers (e.g. Vue hash mode, legacy SPAs).
  //  4. BFCache restore — pageshow with persisted=true.
  // Deduplicates via _lastUrl so rapid replaceState calls don't spam IPC.
  (function () {
    var _lastUrl = location.href;
    function notify() {
      var url = location.href;
      if (url !== _lastUrl) {
        _lastUrl = url;
        videoEvent('navigation');
        _ipc({ type: 'url_changed', url: url });
      }
    }
    // Patch on History.prototype — survives frameworks that snapshot the method
    // reference at module init (React Router, Vue Router, etc.).
    var proto = History.prototype;
    function wrap(method) {
      var orig = proto[method];
      proto[method] = _mask(function () {
        var ret = orig.apply(this, arguments);
        notify();
        return ret;
      }, orig);
    }
    wrap('pushState');
    wrap('replaceState');
    // popstate fires on back/forward and explicit history.go() calls.
    window.addEventListener('popstate', function () { notify(); });
    // hashchange — hash-based routers that don't use pushState.
    window.addEventListener('hashchange', function () { notify(); });
    // BFCache restore: page was frozen in memory and restored on back/forward.
    // `pageshow` with `persisted=true` fires instead of load/DOMContentLoaded.
    // Notify Rust of the URL so the address bar updates, without triggering a
    // full page load cycle (didCommitNavigation/didFinish don't fire for BFCache).
    window.addEventListener('pageshow', function (e) {
      if (e.persisted) { notify(); }
    });
  }());

  // ── SPA title tracking — MutationObserver + setter intercept ──────────────
  // WKWebView's document_title_changed callback doesn't fire for SPA title
  // changes (pushState/replaceState). Two complementary mechanisms cover all
  // frameworks:
  //  1. MutationObserver on <title> — catches innerHTML/textContent mutations
  //     (Next.js <Head>, Remix, static SPAs).
  //  2. document.title setter intercept — catches direct property assignment
  //     (React useEffect, Vue watch, Angular Title service).
  // Deduplicates via _lastTitle so only actual changes fire IPC.
  (function () {
    var _lastTitle = document.title || '';

    function onTitleChange(title) {
      if (title && title !== _lastTitle) {
        _lastTitle = title;
        _ipc({ type: 'title_changed', title: title });
      }
    }

    // 1. MutationObserver — watches <title> element for child/text mutations.
    //    Deferred: <title> may not exist at injection time (document-start).
    function observeTitle() {
      var el = document.querySelector('title');
      if (!el) return;
      new MutationObserver(function () {
        onTitleChange(document.title);
      }).observe(el, { childList: true, characterData: true, subtree: true });
    }

    if (document.querySelector('title')) { observeTitle(); }
    else {
      // SPAs that create <title> dynamically — watch <head> for it to appear.
      var headObs = new MutationObserver(function () {
        if (document.querySelector('title')) {
          headObs.disconnect();
          observeTitle();
        }
      });
      var head = document.head || document.documentElement;
      headObs.observe(head, { childList: true, subtree: true });
    }

    // 2. Setter intercept — catches `document.title = "..."` assignments.
    //    The native setter is preserved so the browser's <title> element still
    //    updates normally; we just get notified as a side effect.
    var titleDesc = Object.getOwnPropertyDescriptor(Document.prototype, 'title')
                 || Object.getOwnPropertyDescriptor(HTMLDocument.prototype, 'title');
    if (titleDesc && titleDesc.set) {
      var origSet = titleDesc.set;
      Object.defineProperty(document, 'title', {
        get: function () { return titleDesc.get ? titleDesc.get.call(this) : _lastTitle; },
        set: function (v) { origSet.call(this, v); onTitleChange(v); },
        configurable: true
      });
    }
  }());

  // ── Media tracking — WeakRef + capture phase, no MutationObserver ─────────
  // WeakRef avoids strong DOM references so removed elements GC naturally.
  // Capture phase catches play/pause/ended on elements that stopPropagation.
  (function () {
    var nextId = 0;
    var playing = new Map();    // id → WeakRef<Element>
    var elToId  = new WeakMap();
    var capture = new Set();    // live getUserMedia/getDisplayMedia tracks
    var lastState = false;
    var poll = null;
    var POLL_MS = 15000;

    function sendState() {
      // Re-verify against the elements themselves rather than trusting the
      // event log: a site can tear a player out of the DOM without ever firing
      // `pause`, which would leave the tab flagged as playing forever.
      playing.forEach(function (ref, id) {
        var el = ref.deref();
        if (!el || !audible(el)) playing.delete(id);
      });
      capture.forEach(function (t) { if (t.readyState === 'ended') capture.delete(t); });
      var nowPlaying = playing.size > 0 || capture.size > 0;
      if (nowPlaying !== lastState) {
        lastState = nowPlaying;
        _ipc({ type: nowPlaying ? 'media:playing' : 'media:paused' });
        // Only a tab claiming media polls, so idle tabs stay fully asleep and
        // a stuck flag self-heals within POLL_MS.
        if (nowPlaying) { poll = setInterval(sendState, POLL_MS); }
        else { clearInterval(poll); poll = null; }
      }
    }
    function isMedia(el) { var t = el && el.tagName; return t === 'VIDEO' || t === 'AUDIO'; }
    // Muted or zero-volume playback makes no sound — timeline autoplay (X,
    // Facebook, Reddit) would otherwise light the tab up as "playing audio".
    function audible(el) { return !el.paused && !el.ended && !el.muted && el.volume > 0; }
    function sync(el) {
      if (!isMedia(el)) return;
      if (audible(el)) addPlaying(el); else removePlaying(el);
    }
    function addPlaying(el) {
      var id = elToId.get(el);
      // Re-set on every call: a pause/play cycle reuses the same id, and the
      // old WeakRef entry was deleted by removePlaying.
      if (id === undefined) { id = nextId++; elToId.set(el, id); }
      playing.set(id, new WeakRef(el));
      sendState();
    }
    function removePlaying(el) {
      if (elToId.has(el)) { playing.delete(elToId.get(el)); }
      sendState();
    }
    ['play', 'playing', 'pause', 'ended', 'emptied', 'volumechange'].forEach(function (t) {
      document.addEventListener(t, function (e) { sync(e.target); }, true);
    });

    // A call (Meet/Zoom/Teams) can route audio through WebAudio and never play
    // an <audio> element, or sit muted for minutes — a live mic/camera/screen
    // track is the reliable "in a call" signal, so it counts as media and keeps
    // the tab out of hibernation/tab-cap eviction.
    function trackStream(stream) {
      stream.getTracks().forEach(function (t) {
        capture.add(t);
        t.addEventListener('ended', sendState);
      });
      sendState();
      return stream;
    }
    var md = navigator.mediaDevices;
    ['getUserMedia', 'getDisplayMedia'].forEach(function (name) {
      if (!md || typeof md[name] !== 'function') return;
      var orig = md[name];
      md[name] = _mask(function () { return orig.apply(md, arguments).then(trackStream); }, orig);
    });
    if (window.MediaStreamTrack) {
      // stop() does not fire `ended` on the stopped track itself.
      var origStop = MediaStreamTrack.prototype.stop;
      MediaStreamTrack.prototype.stop = _mask(function () { origStop.call(this); capture.delete(this); sendState(); }, origStop);
    }

    // A fresh document plays nothing. Rust only clears the tab's playing flag
    // when told to, and a navigation/reload reinjects this script with no
    // event to send — so say it explicitly, or the previous page's flag sticks
    // forever. Reset, not paused: the old page's iframes (tracked by
    // SUBFRAME_MEDIA_SCRIPT) went away with it.
    if (window.top === window) { _ipc({ type: 'media:reset' }); }
  }());

  // ── Autoplay blocking — strip autoplay + defer preload on media elements ──
  // Only targets elements with the `autoplay` attribute (explicit site-initiated
  // autoplay). Removing it and setting preload="none" prevents the browser from
  // fetching media bytes until the user interacts — saving network, CPU, and
  // GPU memory on news/media-heavy pages (typically 3-5 autoplay videos/page).
  // Live call streams (WebRTC `srcObject`) are exempt: calls like Telemost start
  // remote screen/camera/audio via `autoplay`, and blocking it leaves a gray
  // tile. srcObject is usually assigned after insertion, so a source-less
  // element is judged at `loadstart`, when its source is finally known.
  (function () {
    function strip(el) {
      el.removeAttribute('autoplay');
      el.setAttribute('preload', 'none');
      if (!el.paused) el.pause();
    }
    function block(el) {
      if (!el || el.nodeType !== 1) return;
      var els = (el.tagName === 'VIDEO' || el.tagName === 'AUDIO')
        ? [el] : el.querySelectorAll('video[autoplay],audio[autoplay]');
      for (var i = 0; i < els.length; i++) {
        var m = els[i];
        if (m.hasAttribute('autoplay') && (m.hasAttribute('src') || m.querySelector('source'))) strip(m);
      }
    }
    document.addEventListener('loadstart', function (e) {
      var el = e.target;
      if ((el.tagName === 'VIDEO' || el.tagName === 'AUDIO') && el.hasAttribute('autoplay')
          && !(el.srcObject instanceof MediaStream)) strip(el);
    }, true);
    new MutationObserver(function (muts) {
      for (var i = 0; i < muts.length; i++) {
        var ns = muts[i].addedNodes;
        for (var j = 0; j < ns.length; j++) block(ns[j]);
      }
    }).observe(document.documentElement, { childList: true, subtree: true });
    if (document.body) block(document.body);
    else document.addEventListener('DOMContentLoaded', function () { block(document.body); }, { once: true });
  }());

  // ── Speculative preconnect — DNS+TCP+TLS warmup on link hover ─────────────
  // When the pointer hovers a cross-origin link for 150 ms, inject <link
  // rel="preconnect"> and <link rel="dns-prefetch"> for that origin. This
  // resolves DNS + establishes TCP/TLS before the user clicks — saving
  // 100-300 ms of connection setup on the subsequent navigation.
  (function () {
    var _t = null, _done = {};
    document.addEventListener('pointerover', function (e) {
      var a = e.target.closest && e.target.closest('a[href]');
      if (!a) return;
      try {
        var o = new URL(a.href, location.href).origin;
        if (o === location.origin || o === 'null' || _done[o]) return;
        clearTimeout(_t);
        _t = setTimeout(function () {
          _done[o] = 1;
          var d = document.createElement('link');
          d.rel = 'dns-prefetch'; d.href = o;
          document.head.appendChild(d);
          var c = document.createElement('link');
          c.rel = 'preconnect'; c.href = o;
          document.head.appendChild(c);
        }, 150);
      } catch (e) {}
    }, true);
    document.addEventListener('pointerout', function (e) {
      if (e.target.closest && e.target.closest('a[href]')) clearTimeout(_t);
    }, true);
  }());

  // ── Find in page — CSS Custom Highlight API, zero DOM mutation ────────────
  // Guard prevents double-init on navigate-within-document.
  if (!window.__findInPage) {
    var _ranges = [];
    var _idx    = -1;
    var _HL  = 'octoweb-find';
    var _CUR = 'octoweb-find-current';
    // WebKit's time per match grows with their number: 20 000 take seconds to
    // draw, 200 000 hang the page. Same number as in find_bar_html.rs.
    var _MAX_MATCHES = 5000;

    // Inject CSS highlight styles once per document.
    var _style = document.createElement('style');
    _style.textContent =
      '::highlight(octoweb-find){background-color:rgba(255,230,0,.35);color:inherit}' +
      '::highlight(octoweb-find-current){background-color:rgba(255,150,50,.6);color:inherit}';
    (document.head || document.documentElement).appendChild(_style);

    function _scrollMotion() {
      return matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth';
    }

    // The text a search looks through, collected anew each time: pages change
    // between searches. What is not displayed is left out, as a match there
    // would be counted and stepped to without anything to see.
    function _collectNodes() {
      if (!document.body) return [];
      var nodes = [], walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT), n;
      // Numeric whatToShow is ~10x faster than a callback-based filter.
      while ((n = walker.nextNode())) {
        var box = n.parentElement;
        // `display: contents` has no box of its own, though its text shows.
        while (box && !box.checkVisibility({ visibilityProperty: true }) && getComputedStyle(box).display === 'contents') box = box.parentElement;
        if (box && box.checkVisibility({ visibilityProperty: true })) nodes.push(n);
      }
      return nodes;
    }

    function _clearHL(name) {
      var h = CSS.highlights.get(name);
      if (h) h.clear();   // clear ranges first so WebKit repaints
      CSS.highlights.delete(name);
    }

    function _count() {
      _ipc({ type: 'find_count', current: _ranges.length ? _idx + 1 : 0, total: _ranges.length });
    }

    function _valid(r) {
      try { return r.startContainer.isConnected !== false && r.getBoundingClientRect().height > 0; }
      catch (_) { return false; }
    }

    function _hlCur() {
      if (_idx >= 0 && _idx < _ranges.length) {
        var r = _ranges[_idx];
        _clearHL(_CUR);
        if (!_valid(r)) return;
        CSS.highlights.set(_CUR, new Highlight(r));
        var rect = r.getBoundingClientRect();
        if (rect.top < 0 || rect.bottom > window.innerHeight) {
          r.startContainer.parentElement?.scrollIntoView({ behavior: _scrollMotion(), block: 'center' });
        }
      } else { _clearHL(_CUR); }
    }

    // The one letter whose lower case is longer: it would shift every position after it.
    function _lower(s) { return s.replace(/İ/g, 'i').toLowerCase(); }

    window.__findInPage = function (query) {
      _ranges = []; _idx = -1;
      if (!CSS.highlights) { _count(); return; }
      _clearHL(_HL); _clearHL(_CUR);
      if (!query) { _count(); return; }
      var lower = _lower(query), qLen = query.length, nodes = _collectNodes();
      for (var ni = 0; ni < nodes.length && _ranges.length < _MAX_MATCHES; ni++) {
        var text = _lower(nodes[ni].textContent), start = 0, pos;
        while (_ranges.length < _MAX_MATCHES && (pos = text.indexOf(lower, start)) !== -1) {
          var r = new Range();
          r.setStart(nodes[ni], pos);
          r.setEnd(nodes[ni], pos + qLen);
          _ranges.push(r);
          start = pos + qLen;
        }
      }
      if (_ranges.length) {
        // Added one by one: a letter on a long page has more matches than a
        // call can take arguments.
        var all = new Highlight();
        _ranges.forEach(function (r) { all.add(r); });
        CSS.highlights.set(_HL, all);
        _idx = 0;
        _hlCur();
      }
      _count();
    };

    window.__findNext = function () {
      if (!_ranges.length) return;
      _idx = (_idx + 1) % _ranges.length; _hlCur(); _count();
    };

    window.__findPrev = function () {
      if (!_ranges.length) return;
      _idx = (_idx - 1 + _ranges.length) % _ranges.length; _hlCur(); _count();
    };

    window.__findClear = function () {
      _ranges = []; _idx = -1;
      if (CSS.highlights) { _clearHL(_HL); _clearHL(_CUR); }
    };
  }

  // ── Inline AI edit: selection capture & replacement ──────────────────
  window.__inlineEditCapture = function() {
    var el = document.activeElement;
    var sel = window.getSelection();
    var text = '';
    var rect = null;

    if (el && (el.tagName === 'INPUT' || el.tagName === 'TEXTAREA')) {
      text = el.value.substring(el.selectionStart, el.selectionEnd);
      window.__octoweb_edit = { type: 'input', element: el, start: el.selectionStart, end: el.selectionEnd };
      rect = el.getBoundingClientRect();
    } else if (sel && sel.rangeCount > 0 && sel.toString().length > 0) {
      // Only treat as a real selection if there's actually selected text.
      // A collapsed range (caret with no selection) is not useful here — fall
      // through to the "no context" branch below so the modal opens at a sane
      // default position rather than at <body>'s bottom edge.
      text = sel.toString();
      var range = sel.getRangeAt(0);
      window.__octoweb_edit = { type: 'range', range: range.cloneRange() };
      rect = range.getBoundingClientRect();
    }

    // No focused editable + no real selection: clear any stale edit anchor and
    // signal "no position" to the host so it can pick a default. We send NaN
    // (serializes as null in JSON) so Rust can detect the missing position.
    if (!rect || (rect.width === 0 && rect.height === 0)) {
      window.__octoweb_edit = null;
      _ipc({ type: 'inline_edit_ready', text: '', x: null, y: null });
      return;
    }

    var x = rect.left;
    var y = rect.bottom + 4;
    _ipc({ type: 'inline_edit_ready', text: text, x: x, y: y });
  };

  window.__inlineEditReplace = function(newText) {
    var edit = window.__octoweb_edit;
    if (!edit) return;
    window.__octoweb_edit = null;

    // The user may have gone on to another field while the answer was written.
    var sel = window.getSelection();
    var was = document.activeElement;
    var kept = sel.rangeCount ? sel.getRangeAt(0).cloneRange() : null;

    // Typed in rather than set, so ⌘Z takes it back and the page's own editor
    // hears of it: React puts back a value set by script.
    if (edit.type === 'input') {
      edit.element.focus();
      // Gone or disabled by now: the text would land in some other field.
      if (document.activeElement !== edit.element) return;
      // Email and number fields have no positions; the caret is where it was.
      if (edit.start !== null) edit.element.setSelectionRange(edit.start, edit.end);
    } else {
      sel.removeAllRanges();
      sel.addRange(edit.range);
    }
    var typed;
    if (newText) typed = document.execCommand('insertText', false, newText);
    // With nothing selected, deleting would take the character before the caret.
    else typed = edit.type === 'input' && edit.start === edit.end ? true : document.execCommand('delete');
    // Text of the page itself, which cannot be typed into.
    if (!typed && edit.type === 'range') {
      edit.range.deleteContents();
      edit.range.insertNode(document.createTextNode(newText));
    }

    if (was && was !== document.body && was !== document.activeElement) {
      was.focus();
      if (was.isContentEditable && kept) {
        sel.removeAllRanges();
        sel.addRange(kept);
      }
    }
  };

  // ── MCP observability: console + network ring buffers, listener tagging ──
  // Read by browser_console_messages / browser_network_requests and by the
  // snapshot script. All globals are non-enumerable so pages iterating
  // `window` don't trip over them. Buffers cap at 200 entries (FIFO).
  (function () {
    // Every network entry gets a monotonic `seq` (shared across both rings) so
    // the action effect probe can ask "what fired after my click?" even after
    // the ring has rotated.
    // A substring keeps the whole string it was cut from in memory: 200 entries
    // of a page that polls 1 MB held 200 MB. A round trip through JSON copies it.
    var toJson = JSON.stringify, fromJson = JSON.parse;
    function cut(s, max) { return s.length > max ? fromJson(toJson(s.substring(0, max))) : s; }
    var netSeq = 0;
    function ring(seq) {
      var b = [];
      b.push2 = function (e) {
        if (e.level === 'error') videoEvent('console_error');
        if (e.status >= 400 || e.error || (e.type === 'xhr' && e.status === 0)) videoEvent('request_failed');
        if (seq) { e.seq = ++netSeq; window.__octoweb_netseq = netSeq; } b.push(e); if (b.length > 200) b.shift(); };
      return b;
    }
    var con = ring(false), net = ring(true), res = ring(true);
    Object.defineProperty(window, '__octoweb_console', { value: con, configurable: true });
    Object.defineProperty(window, '__octoweb_net', { value: net, configurable: true });
    // Resource-timing ring: beacons, images, scripts, iframes, form posts —
    // everything the fetch/XHR wrappers can't see. Kept separate so a page
    // with 300 images doesn't rotate the fetch/XHR entries out.
    Object.defineProperty(window, '__octoweb_res', { value: res, configurable: true });
    window.__octoweb_netseq = 0;

    // Console wrap — keeps original behavior, mirrors a truncated text line.
    ['log', 'info', 'warn', 'error', 'debug'].forEach(function (level) {
      var orig = console[level];
      console[level] = _mask(function () {
        try {
          var parts = [];
          for (var i = 0; i < arguments.length; i++) {
            var a = arguments[i];
            if (typeof a === 'string') { parts.push(a); }
            else { try { parts.push(JSON.stringify(a)); } catch (e) { parts.push(String(a)); } }
          }
          con.push2({ level: level, text: cut(parts.join(' '), 500), ts: Date.now() });
        } catch (e) {}
        return orig.apply(console, arguments);
      }, orig);
    });
    // CAPTURE phase, deliberately: element-level error events on <script>,
    // <img>, <link> and <iframe> do not bubble, so a two-argument listener here
    // saw script-load failures not at all — the one class of failure where the
    // page is dead and nothing else in this ring will ever fire, because no
    // page JS ran to call console.*.
    window.addEventListener('error', function (e) {
      var t = e.target;
      if (!e.message && t && t !== window && (t.src || t.href)) {
        con.push2({ level: 'error', text: cut('Failed to load ' + (t.tagName || '?') + ' ' + (t.src || t.href), 500), ts: Date.now() });
        return;
      }
      con.push2({ level: 'error', text: cut('Uncaught: ' + e.message + ' @' + (e.filename || '') + ':' + (e.lineno || 0), 500), ts: Date.now() });
    }, true);
    // A blocked inline script (nonce mismatch, missing directive) reports only
    // to the engine's own console, which WKWebView exposes no delegate for —
    // this event is the only programmatic way to see it.
    document.addEventListener('securitypolicyviolation', function (e) {
      con.push2({ level: 'error', text: cut('CSP blocked ' + (e.effectiveDirective || e.violatedDirective || '?') + ': ' + (e.blockedURI || 'inline') + ' @' + (e.sourceFile || '') + ':' + (e.lineNumber || 0), 500), ts: Date.now() });
    }, true);
    window.addEventListener('unhandledrejection', function (e) {
      var r; try { r = String((e.reason && e.reason.message) || e.reason); } catch (err) { r = '?'; }
      con.push2({ level: 'error', text: cut('Unhandled rejection: ' + r, 500), ts: Date.now() });
    });

    // Response bodies let the AI read the API behind a UI without scraping the
    // DOM. Cap at 20 KB, texty content-types only (json/text/xml/urlencoded) —
    // never buffer images or downloads. Body is read from a clone so the page's
    // own consumer is unaffected.
    var BODY_CAP = 20000;
    // `cut` tells the reader that the rest of the body is missing.
    function body(entry, text) {
      entry.body = cut(text, BODY_CAP);
      if (text.length > BODY_CAP) entry.cut = true;
    }
    function textyType(ct) { return /json|text|xml|javascript|urlencoded|graphql/i.test(ct || ''); }

    // fetch/XHR in flight, by start time. An SPA shell sits DOM-quiet while it
    // waits on the API that fills it, so the readiness probe also waits for
    // the network to go quiet (readiness_js.rs).
    var inflight = new Map(), reqSeq = 0;
    var netState = { inflight: inflight, lastDone: 0 };
    Object.defineProperty(window, '__octoweb_inflight', { value: netState, configurable: true });
    function reqStart() { var id = ++reqSeq; inflight.set(id, performance.now()); return id; }
    function reqEnd(id) { if (inflight.delete(id)) netState.lastDone = performance.now(); }

    // fetch wrap
    var origFetch = window.fetch;
    if (origFetch) window.fetch = _mask(function (input, init) {
      var url = ''; try { url = (typeof input === 'string') ? input : ((input && input.url) || String(input)); } catch (e) {}
      var method = (init && init.method) || (input && input.method) || 'GET';
      var t0 = performance.now();
      var entry = null;
      function rec(status, error) {
        entry = { method: method, url: cut(String(url), 300), status: status, type: 'fetch',
                  ms: Math.round(performance.now() - t0), ts: Date.now(), error: error };
        net.push2(entry);
      }
      var rid = reqStart(), p;
      try { p = origFetch.apply(this, arguments); } catch (e) { reqEnd(rid); throw e; }
      return p.then(
        function (res) {
          rec(res.status);
          var bodyRead = false;
          try {
            var ct = res.headers && res.headers.get ? res.headers.get('content-type') : '';
            // event-stream matches /text/ but never resolves: the truncation to
            // BODY_CAP happens inside the callback, so the clone's buffer grows
            // for the life of the connection. AI chat UIs are exactly this
            // traffic, and .text() never delivered a usable body for them anyway.
            if (entry && textyType(ct) && !/event-stream/i.test(ct || '')) {
              // Headers are not the data: the request stays in flight until
              // the body the page is about to render has arrived.
              bodyRead = true;
              res.clone().text().then(function (t) { if (entry) body(entry, String(t)); })
                .catch(function () {}).then(function () { reqEnd(rid); });
            }
          } catch (e) {}
          if (!bodyRead) reqEnd(rid);
          return res;
        },
        function (err) { reqEnd(rid); rec(0, cut(String(err), 200)); throw err; }
      );
    }, origFetch);

    // Resource timing — no status code from this API (responseStatus only on
    // newer WebKit), but it proves *whether* a beacon / image / script fired.
    try {
      var po = new PerformanceObserver(function (l) {
        var es = l.getEntries();
        for (var i = 0; i < es.length; i++) {
          var e = es[i], it = e.initiatorType || 'other';
          if (it === 'fetch' || it === 'xmlhttprequest') continue;
          res.push2({ method: it === 'beacon' ? 'POST' : 'GET', url: cut(String(e.name), 300),
                      status: e.responseStatus || 0, type: it, ms: Math.round(e.duration || 0), ts: Date.now() });
        }
      });
      po.observe({ type: 'resource', buffered: true });
    } catch (e) {}

    // XHR wrap
    var XO = XMLHttpRequest.prototype.open, XS = XMLHttpRequest.prototype.send;
    XMLHttpRequest.prototype.open = _mask(function (m, u) { this.__ow_req = [String(m), String(u)]; return XO.apply(this, arguments); }, XO);
    XMLHttpRequest.prototype.send = _mask(function () {
      var x = this, t0 = performance.now(), rid = reqStart();
      x.addEventListener('loadend', function () {
        reqEnd(rid);
        var i = x.__ow_req || ['?', '?'];
        var entry = { method: i[0], url: cut(i[1], 300), status: x.status, type: 'xhr',
                      ms: Math.round(performance.now() - t0), ts: Date.now() };
        try {
          var ct = x.getResponseHeader && x.getResponseHeader('content-type');
          if (textyType(ct) && (x.responseType === '' || x.responseType === 'text')) {
            body(entry, String(x.responseText || ''));
          }
        } catch (e) {}
        net.push2(entry);
      });
      try { return XS.apply(this, arguments); } catch (e) { reqEnd(rid); throw e; }
    }, XS);

    // Click-listener tagging: lets browser_snapshot surface <div>-buttons whose
    // only interactivity is an addEventListener — invisible to role/tag scans.
    var tagged = new WeakSet();
    Object.defineProperty(window, '__octoweb_listeners', { value: tagged, configurable: true });
    var origAdd = EventTarget.prototype.addEventListener;
    EventTarget.prototype.addEventListener = _mask(function (type) {
      try {
        if ((type === 'click' || type === 'pointerdown' || type === 'mousedown') && this && this.nodeType === 1) tagged.add(this);
      } catch (e) {}
      return origAdd.apply(this, arguments);
    }, origAdd);
  }());

  // ── target=_blank link interceptor ────────────────────────────────────────
  // Clicks on <a target="_blank"> are caught here and routed through IPC to
  // open in a new browser tab. This prevents them from reaching the native
  // createWebViewWithConfiguration handler (which creates a popup window).
  // Genuine window.open() calls (OAuth, sign-up flows) are NOT affected —
  // they bypass this listener and go through the native handler where
  // window.opener is preserved.
  document.addEventListener('click', function (e) {
    videoEvent('click');
    var el = e.target;
    while (el && el.tagName !== 'A') el = el.parentElement;
    if (!el) return;
    var t = (el.getAttribute('target') || '').toLowerCase();
    if (t !== '_blank') return;
    var href = el.href;
    if (!href || href.startsWith('javascript:')) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    _ipc({ type: 'open_new_tab', url: href });
  }, true);

}());
"#;

/// Audio/video playback tracking for subframes, injected into every frame.
///
/// `COMBINED_SCRIPT` runs in the main frame only, so a player embedded in an
/// iframe (YouTube in Google results, embeds in articles) never reached it
/// and the tab never showed as playing. Each iframe document reports under
/// its own random id; Rust counts the tab as playing while any frame does.
/// Element events only: no natives are patched, so nothing here needs the
/// `_mask` toString cover that captcha iframes would otherwise fingerprint.
pub const SUBFRAME_MEDIA_SCRIPT: &str = r#"
(function () {
  'use strict';
  if (window.top === window) return; // the top document is COMBINED_SCRIPT's
  var handlers = window.webkit && window.webkit.messageHandlers;
  if (!handlers || !handlers.ipc) return;
  var ipc = handlers.ipc;
  var frame = Math.random().toString(36).slice(2);
  var nextId = 0;
  var playing = new Map();    // id → WeakRef<Element>
  var elToId  = new WeakMap();
  var lastState = false;
  var poll = null;
  var POLL_MS = 15000;

  function report(on) {
    ipc.postMessage(JSON.stringify({ type: on ? 'media:playing' : 'media:paused', frame: frame }));
  }
  function audible(el) { return !el.paused && !el.ended && !el.muted && el.volume > 0; }
  function sendState() {
    playing.forEach(function (ref, id) {
      var el = ref.deref();
      if (!el || !audible(el)) playing.delete(id);
    });
    var nowPlaying = playing.size > 0;
    if (nowPlaying !== lastState) {
      lastState = nowPlaying;
      report(nowPlaying);
      if (nowPlaying) { poll = setInterval(sendState, POLL_MS); }
      else { clearInterval(poll); poll = null; }
    }
  }
  function sync(el) {
    var t = el && el.tagName;
    if (t !== 'VIDEO' && t !== 'AUDIO') return;
    var id = elToId.get(el);
    if (audible(el)) {
      if (id === undefined) { id = nextId++; elToId.set(el, id); }
      playing.set(id, new WeakRef(el));
    } else if (id !== undefined) {
      playing.delete(id);
    }
    sendState();
  }
  ['play', 'playing', 'pause', 'ended', 'emptied', 'volumechange'].forEach(function (t) {
    document.addEventListener(t, function (e) { sync(e.target); }, true);
  });
  // An iframe removed or navigated mid-playback never fires `pause`.
  window.addEventListener('pagehide', function () {
    if (lastState) { lastState = false; report(false); }
  });
}());
"#;

/// Build the JSON array of items for the overlay palette.
///
/// Tabs come first (always shown). History is already deduplicated by URL in
/// memory (update_url upserts), so we just iterate newest-first, skip open-tab
/// URLs, and cap at 200 entries. visit_count is stored on each HistoryEntry.
///
/// Favicons are referenced via the lazy `octoweb-fav://<domain>` custom
/// protocol (empty string if uncached) instead of inline base64 data-URIs —
/// keeps this payload small even at ~400 items.
pub fn build_items_json(
	tabs: &[browser::Tab],
	history: &[browser::HistoryEntry],
	favicons: &HashMap<String, String>,
	hibernated: &std::collections::HashSet<usize>,
	rss_mb: &HashMap<usize, u64>,
	later: &[crate::later::LaterItem],
	agent_driven: &std::collections::HashSet<usize>,
) -> String {
	let mut items: Vec<serde_json::Value> = Vec::new();

	// ── Later queue — pinned to the top of the empty-query list ─────────────
	for it in later {
		items.push(serde_json::json!({
			"kind": "later",
			"title": it.title,
			"url": it.url,
			"favicon": favicon_ref(&it.url, favicons),
			"visit_count": 0u32,
			"visited_at": it.saved_at,
		}));
	}

	// ── Tabs ──────────────────────────────────────────────────────────────────
	let open_urls: std::collections::HashSet<&str> = tabs.iter().map(|t| t.url.trim_end_matches('/')).collect();
	let visits_by_url: HashMap<&str, u32> = history
		.iter()
		.map(|e| (e.url.trim_end_matches('/'), e.visit_count))
		.collect();

	for tab in tabs {
		// Look up this tab's visit count from history (it's stored there)
		let visits = visits_by_url.get(tab.url.trim_end_matches('/')).copied().unwrap_or(0);
		items.push(serde_json::json!({
			"kind": "tab",
			"tab_id": tab.id,
			"title": tab.title,
			"url": tab.url,
			"favicon": favicon_ref(&tab.url, favicons),
			"visit_count": visits,
			"visited_at": 0u64,  // tabs are live — recency handled in JS as "now"
			"hibernated": hibernated.contains(&tab.id),
			"incognito": tab.incognito,
			"agent": agent_driven.contains(&tab.id),
			"rss_mb": rss_mb.get(&tab.id).copied(),
		}));
	}

	// ── History ───────────────────────────────────────────────────────────────
	// Newest-first (iter().rev()), skip URLs already shown as tabs, cap at 200.
	// Skip blank/internal pages — they're noise in the palette.
	let mut history_count = 0;
	for entry in history.iter().rev() {
		if history_count >= 200 {
			break;
		}
		if entry.url.is_empty() || entry.url == "about:blank" {
			continue;
		}
		if open_urls.contains(entry.url.trim_end_matches('/')) {
			continue;
		}
		items.push(serde_json::json!({
			"kind": "history",
			"title": entry.title,
			"url": entry.url,
			"favicon": favicon_ref(&entry.url, favicons),
			"visit_count": entry.visit_count,
			"visited_at": entry.visited_at,
		}));
		history_count += 1;
	}

	serde_json::to_string(&items).unwrap_or_else(|_| "[]".into())
}

/// Escape a string for safe embedding in a JS template literal (backtick string).
/// Handles: backslash, backtick, `${` (template interpolation), and `</` (script injection).
pub fn escape_js_template(s: &str) -> String {
	let mut out = String::with_capacity(s.len() + s.len() / 8);
	for (i, ch) in s.char_indices() {
		match ch {
			'\\' => out.push_str("\\\\"),
			'`' => out.push_str("\\`"),
			// Escape ${ to prevent template literal interpolation
			'$' if s.as_bytes().get(i + 1) == Some(&b'{') => out.push_str("\\$"),
			// Break up </script> to prevent early HTML parser termination: `<\`
			// here plus the `/` the loop emits next is `<\/`, which reads back as `</`
			'<' if s.as_bytes().get(i + 1) == Some(&b'/') => out.push_str("<\\"),
			_ => out.push(ch),
		}
	}
	out
}

/// Wrap a JS *expression* so its string result is well-formed UTF-16 before it
/// leaves the page.
///
/// wry's `evaluate_script_with_callback` completion handler does
/// `NSJSONSerialization::dataWithJSONObject(...).unwrap()` (wry 0.55
/// `wkwebview/mod.rs:742`). `NSJSONSerialization` returns NSError 3852 ("data
/// couldn't be written because of an error in the content of the data") for a
/// string containing a *lone UTF-16 surrogate* — routine in `innerText` /
/// element text on emoji-heavy pages. wry unwraps that Err and panics on the
/// main thread *inside an Objective-C block*, which cannot unwind → `abort()`
/// (whole-app crash). `String.prototype.toWellFormed()` (WebKit, Safari 17+)
/// replaces lone surrogates with U+FFFD while preserving valid pairs, so the
/// serializer never fails. Guarded so a non-string result or an older engine
/// passes through unchanged.
pub fn well_formed_js(expr: &str) -> String {
	format!("(function(){{var v=({expr});return (typeof v==='string'&&v.toWellFormed)?v.toWellFormed():v;}})()")
}

/// Look up a cached favicon data-URI by domain extracted from the URL.
pub fn cached_favicon<'a>(url: &str, favicons: &'a HashMap<String, String>) -> Option<&'a str> {
	let domain = extract_domain(url)?;
	favicons.get(domain).map(|s| s.as_str())
}

/// Lazy favicon reference for `build_items_json` — an `octoweb-fav://<domain>`
/// URL when the domain has a cached favicon, empty string otherwise (matches
/// the previous "no favicon" semantics, which JS already treats as falsy).
fn favicon_ref(url: &str, favicons: &HashMap<String, String>) -> String {
	match extract_domain(url) {
		Some(domain) if favicons.contains_key(domain) => format!("octoweb-fav://{domain}"),
		_ => String::new(),
	}
}

/// Build the `octoweb-fav://<domain>` response body for the overlay and
/// address-bar custom-protocol handlers — decodes the cached base64 data-URI
/// into raw image bytes so it never has to be inlined into the bulk item JSON.
/// Unknown domain or malformed cache entry → 404 with an empty body.
pub fn favicon_protocol_response(
	domain: &str,
	favicons: &HashMap<String, String>,
) -> Response<std::borrow::Cow<'static, [u8]>> {
	let not_found = || -> Response<std::borrow::Cow<'static, [u8]>> {
		Response::builder().status(404).body(Vec::new().into()).unwrap()
	};
	let Some(data_uri) = favicons.get(domain) else {
		return not_found();
	};
	let Some((mime, b64)) = data_uri
		.strip_prefix("data:")
		.and_then(|rest| rest.split_once(";base64,"))
	else {
		return not_found();
	};
	use base64::Engine;
	let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) else {
		return not_found();
	};
	Response::builder()
		.header("Content-Type", mime)
		.header("Access-Control-Allow-Origin", "*")
		.body(bytes.into())
		.unwrap()
}

/// `octoweb-fav://<domain>` for the mail pane's sender logos. Mail comes from
/// a subdomain of the site more often than not (`mail.notion.so`), so this
/// tries the domain, its `www.` form, then each parent down to two labels.
pub fn sender_favicon_response(
	domain: &str,
	favicons: &HashMap<String, String>,
) -> Response<std::borrow::Cow<'static, [u8]>> {
	let mut d = domain;
	loop {
		for key in [d.to_string(), format!("www.{d}")] {
			if favicons.contains_key(&key) {
				return favicon_protocol_response(&key, favicons);
			}
		}
		match d.split_once('.') {
			Some((_, parent)) if parent.contains('.') => d = parent,
			_ => return favicon_protocol_response(domain, favicons),
		}
	}
}

/// Extract the domain (host) from a URL, e.g. "https://example.com/path" → "example.com".
pub fn extract_domain(url: &str) -> Option<&str> {
	let after_scheme = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
	after_scheme.split('/').next().filter(|h| !h.is_empty())
}

#[cfg(test)]
mod tests {
	#[test]
	fn pane_pages_load_once_and_keep_their_frames() {
		let allow = super::pane_navigation_policy();
		assert!(allow("about:blank".into()), "the page's own HTML");
		assert!(allow("about:srcdoc".into()), "a mail body");
		assert!(allow("blob:null/0b1c".into()), "an attachment preview");
		assert!(!allow("about:blank".into()), "back to the blank page");
		assert!(!allow("https://example.com/".into()));
	}

	/// The header shows as much of each tab's shortcut as fits, by its real keys.
	#[test]
	fn pane_tabs_show_as_much_of_their_shortcut_as_fits() {
		use super::PANE_KEYS_JS;
		let source = format!(
			"const tabWidth = {{ full: 230, none: 130 }};
			const part = () => ({{ textContent: '' }});
			const i = part(), b = part(), tab = {{ firstChild: {{ textContent: 'Mail ' }} }};
			const key = {{ getAttribute: () => 'inbox', querySelector: s => s === 'i' ? i : b, parentNode: tab }};
			let level = '', stacked = false, width = 0, controlsWidth = 100;
			const rect = right => ({{ getBoundingClientRect: () => ({{ right: right() }}) }});
			const tabs = rect(() => tabWidth[level]);
			const controls = rect(() => tabWidth[level] + controlsWidth);
			const bar = {{
				...rect(() => width),
				querySelector: s => ({{ '.seg': tabs, '#close-btn': controls }})[s],
				setAttribute: (attr, v) => {{ if (attr === 'data-keys') level = v; else stacked = true; }},
				removeAttribute: () => {{ stacked = false; }},
			}};
			const getComputedStyle = () => ({{ paddingRight: '6px' }});
			const document = {{ getElementById: () => bar, querySelectorAll: () => [key] }};
			let resize, mutate;
			class ResizeObserver {{ constructor(cb) {{ resize = cb; }} observe() {{}} }}
			class MutationObserver {{ constructor(cb) {{ mutate = cb; }} observe() {{}} }}
			{PANE_KEYS_JS}
			const mode = () => [level, stacked];
			const levels = [336, 335, 276, 275, 236, 235, 175, 336].map(w => {{ width = w; resize(); return mode(); }});
			controlsWidth = 170;
			mutate();
			levels.push(mode());
			controlsWidth = 50;
			width = 200;
			mutate();
			levels.push(mode());
			controlsWidth = 100;
			width = 336;
			mutate();
			levels.push(mode());
			paneKeys([{{ id: 'inbox', keys: ['⌘', '⇧', 'I'] }}]);
			const bound = [key.hidden, i.textContent, b.textContent, tab.title];
			paneKeys([{{ id: 'inbox', keys: [] }}]);
			console.log(JSON.stringify([levels, bound, [key.hidden, tab.title]]));"
		);
		let Some(out) = crate::a2ui_js::run_node("pane_keys", &source, &[]) else {
			return;
		};
		assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
		let got: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
		assert_eq!(
			got,
			serde_json::json!([
				[
					["full", false],
					["full", true],
					["full", true],
					["full", true],
					["full", true],
					["none", true],
					["none", true],
					["full", false],
					["full", true],
					["none", false],
					["full", false]
				],
				[false, "⌘⇧", "I", "Mail (⌘⇧I)"],
				[true, "Mail"]
			])
		);
	}

	/// `</` is broken up for the HTML parser yet must read back as itself —
	/// an extra `/` turned every closing tag in chat text into `<//tag>`.
	#[test]
	fn closing_tags_escape_to_themselves() {
		let escaped = super::escape_js_template("<b>x</b></script>");
		assert_eq!(escaped, r"<b>x<\/b><\/script>");
		assert!(!escaped.contains("</"));
	}
}
