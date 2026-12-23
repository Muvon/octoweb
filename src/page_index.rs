//! Full-text memory of visited pages — "I saw it somewhere last week".
//!
//! The first few KB of each page's visible text, kept in memory and scanned per
//! query: at the cap that is about 12 MB, a few milliseconds, and an index of
//! its words would take more memory than the text. Persisted as plain JSON next
//! to history.json. Private tabs never reach it — callers skip them first.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;

const MAX_DOCS: usize = 2000;
const MAX_TEXT: usize = 6000;
const MIN_TERM_LEN: usize = 2;
const SNIPPET_CHARS: usize = 140;

#[derive(Serialize, Deserialize, Clone)]
struct Doc {
	url: String,
	title: String,
	visited_at: u64,
	text: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Hit {
	pub title: String,
	pub url: String,
	pub visited_at: u64,
	pub snippet: String,
}

#[derive(Default, Clone)]
pub struct PageIndex {
	/// Oldest visit first.
	docs: Vec<Doc>,
}

impl PageIndex {
	pub fn load() -> Self {
		let docs: Vec<Doc> = std::fs::read_to_string(path())
			.ok()
			.and_then(|s| serde_json::from_str(&s).ok())
			.unwrap_or_default();
		Self { docs }
	}

	pub fn save(&self) {
		let p = path();
		if let Some(parent) = p.parent() {
			let _ = std::fs::create_dir_all(parent);
		}
		match serde_json::to_string(&self.docs) {
			Ok(s) => {
				if let Err(e) = crate::config::write_atomic(&p, &s) {
					tracing::warn!(error = %e, "Failed to write page index");
				}
			}
			Err(e) => tracing::warn!(error = %e, "Failed to serialize page index"),
		}
	}

	/// Index (or re-index) one page. Empty text is ignored so a blank paint
	/// never overwrites a good snapshot of the same URL.
	pub fn index(&mut self, url: &str, title: &str, text: &str) {
		self.index_capped(url, title, text, MAX_DOCS);
	}

	fn index_capped(&mut self, url: &str, title: &str, text: &str, max_docs: usize) {
		let mut text = collapse_ws(text);
		if text.is_empty() {
			return;
		}
		text.truncate(floor_char_boundary(&text, MAX_TEXT));
		self.remove(url);
		if self.docs.len() >= max_docs {
			self.docs.drain(..=self.docs.len() - max_docs);
		}
		self.docs.push(Doc {
			url: url.to_string(),
			title: title.to_string(),
			visited_at: unix_now(),
			text,
		});
	}

	/// Forget a page. Returns whether it was known.
	pub fn remove(&mut self, url: &str) -> bool {
		let key = url.trim_end_matches('/');
		let before = self.docs.len();
		self.docs.retain(|d| d.url.trim_end_matches('/') != key);
		self.docs.len() != before
	}

	/// AND over every query word, each matched as a prefix. Most recent first.
	pub fn search(&self, query: &str, limit: usize) -> Vec<Hit> {
		let words: Vec<String> = tokenize(query).into_iter().collect();
		if words.is_empty() {
			return Vec::new();
		}
		self.docs
			.iter()
			.rev()
			.filter(|d| {
				let (title, text) = (d.title.to_lowercase(), d.text.to_lowercase());
				words
					.iter()
					.all(|w| has_word_prefix(&text, w) || has_word_prefix(&title, w))
			})
			.take(limit)
			.map(|d| Hit {
				title: d.title.clone(),
				url: d.url.clone(),
				visited_at: d.visited_at,
				snippet: snippet(&d.text, &words[0]),
			})
			.collect()
	}
}

/// Whether a word of `text` starts with `prefix`; both are lowercase.
fn has_word_prefix(text: &str, prefix: &str) -> bool {
	text.match_indices(prefix)
		.any(|(i, _)| !text[..i].ends_with(char::is_alphanumeric))
}

fn path() -> PathBuf {
	crate::config::base_dir().join("octoweb").join("page_index.json")
}

fn unix_now() -> u64 {
	std::time::SystemTime::now()
		.duration_since(std::time::UNIX_EPOCH)
		.map(|d| d.as_secs())
		.unwrap_or(0)
}

/// Lowercase alphanumeric runs, deduplicated.
fn tokenize(text: &str) -> HashSet<String> {
	text.to_lowercase()
		.split(|c: char| !c.is_alphanumeric())
		.filter(|t| t.chars().count() >= MIN_TERM_LEN)
		.map(str::to_string)
		.collect()
}

fn collapse_ws(text: &str) -> String {
	text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn floor_char_boundary(s: &str, mut i: usize) -> usize {
	if i >= s.len() {
		return s.len();
	}
	while !s.is_char_boundary(i) {
		i -= 1;
	}
	i
}

/// A window of text around the first occurrence of `word` (case-insensitive),
/// or the start of the text when the match is only in the title.
fn snippet(text: &str, word: &str) -> String {
	let lower = text.to_lowercase();
	let start = match lower.find(word) {
		Some(pos) => pos.saturating_sub(SNIPPET_CHARS / 3),
		None => 0,
	};
	let start = floor_char_boundary(text, start);
	// `find` on the lowercased copy can drift past a multi-byte case fold;
	// clamp to the source string.
	let start = start.min(text.len());
	let end = floor_char_boundary(text, (start + SNIPPET_CHARS).min(text.len()));
	let mut out = String::new();
	if start > 0 {
		out.push('…');
	}
	out.push_str(text[start..end].trim());
	if end < text.len() {
		out.push('…');
	}
	out
}

#[cfg(test)]
mod tests {
	use super::*;

	fn idx() -> PageIndex {
		let mut i = PageIndex::default();
		i.index(
			"https://a.example/pricing",
			"Acme pricing",
			"Team plan costs 49 dollars per seat monthly",
		);
		i.index(
			"https://b.example/blog",
			"Rust notes",
			"Borrow checker essay about lifetimes and seats",
		);
		i
	}

	#[test]
	fn prefix_and_terms_intersect() {
		let i = idx();
		let hits = i.search("seat", 10);
		assert_eq!(hits.len(), 2, "prefix 'seat' matches seat and seats");
		let hits = i.search("seat dollar", 10);
		assert_eq!(hits.len(), 1);
		assert_eq!(hits[0].url, "https://a.example/pricing");
		assert!(hits[0].snippet.contains("49 dollars"));
		assert!(i.search("nothinghere", 10).is_empty());
		assert!(i.search("", 10).is_empty());
	}

	#[test]
	fn reindex_replaces_and_cap_evicts_oldest() {
		let mut i = idx();
		i.index("https://a.example/pricing/", "Acme pricing", "Now free for everyone");
		assert!(i.search("dollar", 10).is_empty(), "old text gone");
		assert_eq!(i.search("free", 10).len(), 1);
		assert_eq!(i.docs.len(), 2, "same URL with trailing slash replaced, not duplicated");

		i.index_capped("https://c.example", "C", "third page", 2);
		assert_eq!(i.docs.len(), 2);
		assert!(i.search("lifetimes", 10).is_empty(), "oldest doc evicted");
		assert_eq!(i.search("third", 10).len(), 1);
		// Empty text never overwrites.
		i.index("https://c.example", "C", "   ");
		assert_eq!(i.search("third", 10).len(), 1);
	}

	#[test]
	fn a_word_matches_from_its_start_whatever_the_case() {
		let mut i = PageIndex::default();
		i.index("https://a.example", "Über uns", "Warehouse, in-house and WAREHOUSES");
		assert_eq!(i.search("wareHOUSE", 10).len(), 1);
		assert_eq!(i.search("über", 10).len(), 1, "the title counts");
		assert_eq!(i.search("house", 10).len(), 1, "a hyphen starts a word");
		assert!(i.search("arehouse", 10).is_empty(), "not from inside a word");
	}

	#[test]
	fn a_removed_page_is_not_found() {
		let mut i = idx();
		assert!(
			i.remove("https://a.example/pricing/"),
			"the trailing slash does not matter"
		);
		assert!(!i.remove("https://a.example/pricing"));
		assert!(i.search("dollar", 10).is_empty());
		assert_eq!(i.search("borrow", 10).len(), 1);
	}

	#[test]
	fn the_limit_keeps_the_latest_visits() {
		let mut i = PageIndex::default();
		for n in 0..5 {
			i.index(&format!("https://{n}.example"), "page", "shared words");
		}
		let urls: Vec<String> = i.search("shared", 2).into_iter().map(|h| h.url).collect();
		assert_eq!(urls, ["https://4.example", "https://3.example"]);
	}
}
