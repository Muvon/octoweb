//! Smart tab hibernation driven by macOS memory pressure.
//!
//! Follows the kernel's own memory pressure level and scores background tabs
//! for hibernation. When memory is tight, the highest-scoring tabs have their
//! WebViews destroyed (freeing the XPC WebContent process) while tab metadata
//! (URL, title, favicon) is preserved. The tab is restored on demand via the
//! existing `pending_tabs` lazy-load mechanism.
//!
//! Zero configuration — thresholds are derived from actual system state.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use wry::{WebView, WebViewExtMacOS};

use crate::browser::Tab;
use crate::workspace::Workspace;
use crate::{dialog_patch, nav_error_patch, site_permissions, site_proxy, tab_stats};

// ── Memory pressure detection ────────────────────────────────────────────────

/// System memory pressure level, as macOS itself sees it (Activity Monitor's
/// green, yellow and red).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryPressure {
	/// No action needed.
	Normal,
	/// The system is compressing memory — gently hibernate idle tabs.
	Warning,
	/// The system is about to kill processes — aggressively hibernate.
	Critical,
}

impl MemoryPressure {
	/// From `kern.memorystatus_vm_pressure_level`: the `DISPATCH_MEMORYPRESSURE_*`
	/// values 1, 2 and 4.
	fn from_level(level: i32) -> Self {
		match level {
			4 => Self::Critical,
			2 => Self::Warning,
			_ => Self::Normal,
		}
	}
}

/// Query macOS for the current memory pressure; `Normal` when it won't say.
/// The share of free pages is no substitute: macOS keeps memory full of caches,
/// so a healthy Mac shows little of it free.
pub fn system_memory_pressure() -> MemoryPressure {
	let mut level: i32 = 0;
	let mut len = std::mem::size_of::<i32>();
	let ret = unsafe {
		libc::sysctlbyname(
			c"kern.memorystatus_vm_pressure_level".as_ptr(),
			&mut level as *mut _ as _,
			&mut len,
			std::ptr::null_mut(),
			0,
		)
	};
	if ret != 0 {
		return MemoryPressure::Normal;
	}
	MemoryPressure::from_level(level)
}

// ── Hibernation scoring ──────────────────────────────────────────────────────

/// Grace period — never hibernate a tab that was active less than 30 s ago.
const GRACE_SECS: f32 = 30.0;
/// Idle time at which the time weight saturates to 1.0.
const IDLE_CAP_SECS: f32 = 300.0; // 5 minutes
/// RSS at which the memory weight saturates to 1.0.
const RSS_CAP_BYTES: f32 = 200.0 * 1024.0 * 1024.0; // 200 MB

/// Compute a hibernation score for a single tab.
/// Higher score = more likely to be hibernated.
/// Returns `None` if the tab is protected (should never be hibernated).
fn hibernation_score(
	tab: &Tab,
	rss_bytes: u64,
	mru_position: usize,
	mru_len: usize,
	active_id: usize,
	media_playing: &HashSet<usize>,
	now: Instant,
) -> Option<f32> {
	// Protection rules
	if tab.id == active_id {
		return None;
	}
	if tab.is_playing_audio || media_playing.contains(&tab.id) {
		return None;
	}
	if tab.url == "about:blank" {
		return None;
	}

	let idle_secs = now.duration_since(tab.last_active_at).as_secs_f32();
	if idle_secs < GRACE_SECS {
		return None;
	}

	// Time weight (70%): how long since last viewed, capped at 5 min
	let time_w = (idle_secs / IDLE_CAP_SECS).min(1.0);

	// Memory weight (20%): RSS of the WebContent process
	let mem_w = (rss_bytes as f32 / RSS_CAP_BYTES).min(1.0);

	// MRU recency weight (10%): position in MRU list (0 = most recent)
	let mru_w = if mru_len > 1 {
		mru_position as f32 / (mru_len - 1) as f32
	} else {
		0.0
	};

	Some(time_w * 0.70 + mem_w * 0.20 + mru_w * 0.10)
}

// ── Total system memory ─────────────────────────────────────────────────────

/// Detect total physical memory in bytes (via sysctl hw.memsize). Call once at startup.
pub fn total_system_memory() -> u64 {
	let mut memsize: u64 = 0;
	let mut len = std::mem::size_of::<u64>();
	let name = c"hw.memsize";
	let ret = unsafe {
		libc::sysctlbyname(
			name.as_ptr(),
			&mut memsize as *mut _ as _,
			&mut len,
			std::ptr::null_mut(),
			0,
		)
	};
	if ret != 0 || memsize == 0 {
		8 * 1024 * 1024 * 1024 // fallback: assume 8 GB
	} else {
		memsize
	}
}

// ── Proactive thresholds (adaptive to system RAM) ───────────────────────────

/// Single point on the RAM/threshold curve. Interpolated between in
/// `ProactiveConfig::modern`.
#[derive(Debug, Clone, Copy)]
struct ThresholdPoint {
	ram_gb: f64,
	frozen_idle_secs: f64,
	cold_idle_secs: f64,
	cold_tab_threshold: f64,
	cold_rss_mb: f64,
}

// Modern-laptop friendly curve. 8 GB matches the historical "tight" baseline;
// 16 GB and up are deliberately looser so users with modern Macs don't see
// tabs reloading after a coffee break. Interpolated linearly between points.
const MODERN_CURVE: &[ThresholdPoint] = &[
	ThresholdPoint {
		ram_gb: 8.0,
		frozen_idle_secs: 600.0,
		cold_idle_secs: 180.0,
		cold_tab_threshold: 6.0,
		cold_rss_mb: 250.0,
	},
	ThresholdPoint {
		ram_gb: 16.0,
		frozen_idle_secs: 1200.0,
		cold_idle_secs: 480.0,
		cold_tab_threshold: 12.0,
		cold_rss_mb: 500.0,
	},
	ThresholdPoint {
		ram_gb: 32.0,
		frozen_idle_secs: 1800.0,
		cold_idle_secs: 720.0,
		cold_tab_threshold: 18.0,
		cold_rss_mb: 800.0,
	},
	ThresholdPoint {
		ram_gb: 64.0,
		frozen_idle_secs: 2700.0,
		cold_idle_secs: 1200.0,
		cold_tab_threshold: 30.0,
		cold_rss_mb: 1500.0,
	},
];

// Legacy aggressive curve — original sqrt(ram_gb/8) scaling. Kept verbatim so
// users on tight machines (or anyone who wants the old behavior) can opt in
// via Config::aggressive_hibernation.
const AGG_BASE_FROZEN_IDLE_SECS: f64 = 600.0;
const AGG_BASE_COLD_IDLE_SECS: f64 = 180.0;
const AGG_BASE_COLD_TAB_THRESHOLD: f64 = 6.0;
const AGG_BASE_COLD_RSS_BYTES: f64 = 250.0 * 1024.0 * 1024.0;

// Runaway guard: any tab whose WebContent process exceeds this RSS while idle
// for at least `RUNAWAY_IDLE_SECS` gets hibernated regardless of pressure or
// thresholds. Catches single misbehaving pages eating the whole machine.
const RUNAWAY_RSS_BYTES: u64 = 1_500 * 1024 * 1024;
const RUNAWAY_IDLE_SECS: u64 = 60;

/// Pre-computed proactive hibernation thresholds scaled to system RAM.
/// Created once at startup and reused every 60-second cycle.
#[derive(Debug, Clone, Copy)]
pub struct ProactiveConfig {
	/// Idle seconds after which a tab is "frozen" and always hibernated.
	pub frozen_idle_secs: u64,
	/// Idle seconds after which a "cold" tab is hibernated when resources are scarce.
	pub cold_idle_secs: u64,
	/// Background tab count above which cold tabs are hibernated.
	pub cold_tab_threshold: usize,
	/// RSS in bytes above which a cold tab is hibernated regardless of tab count.
	pub cold_rss_bytes: u64,
	/// RSS in bytes above which a single tab is hibernated unconditionally
	/// after being idle for `RUNAWAY_IDLE_SECS`. Acts as an emergency brake
	/// on runaway WebContent processes.
	pub runaway_rss_bytes: u64,
	/// Idle threshold (seconds) for the runaway guard.
	pub runaway_idle_secs: u64,
}

impl ProactiveConfig {
	/// Modern-laptop friendly: linear interpolation across MODERN_CURVE.
	/// Tabs survive longer on 16 GB+ machines than the old sqrt scaling.
	pub fn modern(total_bytes: u64) -> Self {
		let ram_gb = total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
		let (frozen, cold, tabs, rss_mb) = interpolate_curve(ram_gb, MODERN_CURVE);
		Self {
			frozen_idle_secs: frozen as u64,
			cold_idle_secs: cold as u64,
			cold_tab_threshold: tabs as usize,
			cold_rss_bytes: (rss_mb * 1024.0 * 1024.0) as u64,
			runaway_rss_bytes: RUNAWAY_RSS_BYTES,
			runaway_idle_secs: RUNAWAY_IDLE_SECS,
		}
	}

	/// Aggressive (legacy): sqrt(ram_gb/8) scaling. For users on tight RAM or
	/// who want quicker reclamation.
	pub fn aggressive(total_bytes: u64) -> Self {
		let ram_gb = total_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
		let factor = (ram_gb / 8.0).max(1.0).sqrt();
		Self {
			frozen_idle_secs: (AGG_BASE_FROZEN_IDLE_SECS * factor).min(1800.0) as u64,
			cold_idle_secs: (AGG_BASE_COLD_IDLE_SECS * factor).min(900.0) as u64,
			cold_tab_threshold: (AGG_BASE_COLD_TAB_THRESHOLD * factor).min(24.0) as usize,
			cold_rss_bytes: (AGG_BASE_COLD_RSS_BYTES * factor).min(1024.0 * 1024.0 * 1024.0) as u64,
			runaway_rss_bytes: RUNAWAY_RSS_BYTES,
			runaway_idle_secs: RUNAWAY_IDLE_SECS,
		}
	}

	/// Pick the right curve based on the user's `aggressive_hibernation` setting.
	pub fn from_total_memory(total_bytes: u64, aggressive: bool) -> Self {
		if aggressive {
			Self::aggressive(total_bytes)
		} else {
			Self::modern(total_bytes)
		}
	}
}

/// Linear interpolation across the RAM/threshold curve. Clamps below the
/// first point and above the last point (no extrapolation).
fn interpolate_curve(ram_gb: f64, curve: &[ThresholdPoint]) -> (f64, f64, f64, f64) {
	debug_assert!(!curve.is_empty());
	if ram_gb <= curve[0].ram_gb {
		let p = curve[0];
		return (
			p.frozen_idle_secs,
			p.cold_idle_secs,
			p.cold_tab_threshold,
			p.cold_rss_mb,
		);
	}
	for window in curve.windows(2) {
		let lo = window[0];
		let hi = window[1];
		if ram_gb <= hi.ram_gb {
			let t = (ram_gb - lo.ram_gb) / (hi.ram_gb - lo.ram_gb);
			return (
				lo.frozen_idle_secs + t * (hi.frozen_idle_secs - lo.frozen_idle_secs),
				lo.cold_idle_secs + t * (hi.cold_idle_secs - lo.cold_idle_secs),
				lo.cold_tab_threshold + t * (hi.cold_tab_threshold - lo.cold_tab_threshold),
				lo.cold_rss_mb + t * (hi.cold_rss_mb - lo.cold_rss_mb),
			);
		}
	}
	let p = curve[curve.len() - 1];
	(
		p.frozen_idle_secs,
		p.cold_idle_secs,
		p.cold_tab_threshold,
		p.cold_rss_mb,
	)
}

/// Proactive hibernation — runs on a 60 s timer regardless of memory pressure.
///
/// Two tiers (thresholds scaled to system RAM via `ProactiveConfig`):
/// - **Frozen** (idle > threshold): always hibernate, no conditions.
/// - **Cold** (idle > threshold): hibernate if too many background tabs OR this
///   tab's WebContent process exceeds the RSS threshold.
///
/// Protected tabs (active, audio-playing, about:blank, pending-swap) are skipped;
/// `agent_driven` tabs are skipped too, unless they trip the runaway guard.
#[allow(clippy::too_many_arguments)]
pub fn pick_proactive_victims(
	tabs: &[Tab],
	tab_webviews: &HashMap<usize, WebView>,
	pending_tabs: &HashMap<usize, String>,
	pending_swap: Option<(usize, usize)>,
	active_id: usize,
	media_playing: &HashSet<usize>,
	agent_driven: &HashSet<usize>,
	config: &ProactiveConfig,
) -> Vec<usize> {
	let now = Instant::now();
	// How many background WebViews exist (exclude the active one).
	let background_count = tab_webviews.len().saturating_sub(1);

	let (swap_old, swap_new) = match pending_swap {
		Some((old, new)) => (Some(old), Some(new)),
		None => (None, None),
	};

	tabs.iter()
		.filter(|t| tab_webviews.contains_key(&t.id) && !pending_tabs.contains_key(&t.id))
		// A private tab's cookies live only as long as its WebView: hibernating
		// one would sign the user out.
		.filter(|t| !t.incognito)
		.filter(|t| swap_old != Some(t.id) && swap_new != Some(t.id))
		.filter(|t| {
			if t.id == active_id {
				return false;
			}
			if t.is_playing_audio || media_playing.contains(&t.id) {
				return false;
			}
			if t.url == "about:blank" {
				return false;
			}

			let idle = now.duration_since(t.last_active_at).as_secs();

			// Runaway guard: a single tab eating an absurd amount of RAM gets
			// hibernated as soon as it's been idle for a minute, regardless
			// of pressure or thresholds.
			if idle > config.runaway_idle_secs {
				let rss = sample_tab_rss(t.id, tab_webviews);
				if rss > config.runaway_rss_bytes {
					return true;
				}
			}

			if agent_driven.contains(&t.id) {
				return false;
			}
			// Frozen: idle > threshold — always hibernate.
			if idle > config.frozen_idle_secs {
				return true;
			}

			// Cold: idle > threshold — hibernate if resources are scarce.
			if idle > config.cold_idle_secs {
				if background_count > config.cold_tab_threshold {
					return true;
				}
				// Sample this tab's RSS; hibernate if heavy.
				let rss = sample_tab_rss(t.id, tab_webviews);
				if rss > config.cold_rss_bytes {
					return true;
				}
			}

			false
		})
		.map(|t| t.id)
		.collect()
}

/// Shared RSS sampling — used by both proactive and reactive paths.
fn sample_tab_rss(tab_id: usize, tab_webviews: &HashMap<usize, WebView>) -> u64 {
	tab_webviews
		.get(&tab_id)
		.and_then(|wv| {
			let ptr = objc2::rc::Retained::as_ptr(&wv.webview()) as usize;
			let pid = tab_stats::webview_pid(ptr)?;
			let (rss, _) = tab_stats::sample_pid(pid)?;
			Some(rss)
		})
		.unwrap_or(0)
}

// ── Victim selection ─────────────────────────────────────────────────────────

/// Pick tabs to hibernate based on current memory pressure.
///
/// Returns tab IDs sorted by score (highest first), up to the limit
/// dictated by pressure level. Only considers tabs that have a live WebView
/// (not already pending/hibernated).
///
/// `pending_swap` contains (old_visible_id, new_loading_id) for tabs mid-transition.
/// Both tabs are protected from hibernation until the swap completes, as are
/// the `agent_driven` tabs an MCP agent is working in.
#[allow(clippy::too_many_arguments)]
pub fn pick_victims(
	tabs: &[Tab],
	tab_webviews: &HashMap<usize, WebView>,
	pending_tabs: &HashMap<usize, String>,
	pending_swap: Option<(usize, usize)>,
	mru: &[usize],
	active_id: usize,
	media_playing: &HashSet<usize>,
	agent_driven: &HashSet<usize>,
	pressure: MemoryPressure,
) -> Vec<usize> {
	let max_victims = match pressure {
		MemoryPressure::Normal => return Vec::new(),
		MemoryPressure::Warning => 1,
		MemoryPressure::Critical => 3,
	};

	let now = Instant::now();
	let mru_len = mru.len();

	// Tabs involved in a pending swap are mid-transition — don't hibernate
	let (swap_old, swap_new) = match pending_swap {
		Some((old, new)) => (Some(old), Some(new)),
		None => (None, None),
	};

	let mut scored: Vec<(usize, f32)> = tabs
		.iter()
		.filter(|t| {
			// Only consider tabs with a live WebView (not already hibernated/pending)
			tab_webviews.contains_key(&t.id) && !pending_tabs.contains_key(&t.id)
		})
		.filter(|t| {
			// Exclude tabs involved in pending_swap
			swap_old != Some(t.id) && swap_new != Some(t.id)
		})
		.filter(|t| !agent_driven.contains(&t.id))
		.filter(|t| !t.incognito) // see pick_proactive_victims
		.filter_map(|t| {
			let mru_pos = mru.iter().position(|&id| id == t.id).unwrap_or(mru_len);
			let rss = sample_tab_rss(t.id, tab_webviews);
			let score = hibernation_score(t, rss, mru_pos, mru_len, active_id, media_playing, now)?;
			Some((t.id, score))
		})
		.collect();

	// Sort by score descending — highest score = best candidate
	scored.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
	scored.truncate(max_victims);
	scored.into_iter().map(|(id, _)| id).collect()
}

/// Destroy the WebViews of `victims`, which frees their WebContent processes,
/// and leave each tab's URL in `pending_tabs` for when it is next shown.
pub fn hibernate(
	ws: &mut Workspace,
	victims: Vec<usize>,
	pending_tabs: &mut HashMap<usize, String>,
	media_playing: &mut HashSet<usize>,
) {
	for id in victims {
		let Some(wv) = ws.webviews.get(&id) else {
			continue;
		};
		let wv_ptr = objc2::rc::Retained::as_ptr(&wv.webview()) as usize;
		// A tab with the camera or microphone on is in a call.
		if site_permissions::is_capturing(wv_ptr) {
			continue;
		}
		let url = ws
			.tabs
			.lock()
			.unwrap()
			.tabs()
			.iter()
			.find(|t| t.id == id)
			.map(|t| t.url.clone());
		let Some(url) = url.filter(|u| !u.is_empty()) else {
			continue;
		};
		// Before the WebView goes: these hold callbacks keyed by its pointer.
		nav_error_patch::unregister(wv_ptr);
		site_proxy::unregister(wv_ptr);
		site_permissions::forget(wv_ptr);
		dialog_patch::unregister(wv_ptr);
		ws.webviews.remove(&id);
		media_playing.remove(&id);
		tracing::debug!(tab_id = id, workspace = %ws.id, url = %url, "hibernated tab");
		pending_tabs.insert(id, url);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn pressure_levels_are_the_kernels() {
		assert_eq!(MemoryPressure::from_level(0), MemoryPressure::Normal);
		assert_eq!(MemoryPressure::from_level(1), MemoryPressure::Normal);
		assert_eq!(MemoryPressure::from_level(2), MemoryPressure::Warning);
		assert_eq!(MemoryPressure::from_level(4), MemoryPressure::Critical);
	}
}
