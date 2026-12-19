//! IMAP delivery bounds and scheduling policy, independent of the mail runtime.

use std::time::Duration;

pub(crate) const POLL_MIN: Duration = Duration::from_secs(15);
pub(crate) const POLL_MAX: Duration = Duration::from_secs(60);
pub(crate) const MIN_BACKOFF: Duration = Duration::from_secs(2);
pub(crate) const MAX_BACKOFF: Duration = Duration::from_secs(300);

/// Bound the UID interval by the SELECT snapshot, never by '*' (which
/// reverses a range if the last UID is below its lower bound).
pub(crate) fn uid_interval(checkpoint: Option<u32>, next: Option<u32>) -> Result<Option<(u32, u32)>, String> {
	let lower = checkpoint.unwrap_or(1);
	let upper = next.map_or(u32::MAX, |n| n.saturating_sub(1));
	if next.is_some_and(|n| n == 0 || n < lower) {
		return Err("SELECT: invalid or regressed UIDNEXT".into());
	}
	Ok((lower <= upper).then_some((lower, upper)))
}

/// One per account and logical folder worker, shared by its successive connections.
#[derive(Default)]
pub(crate) struct DeliveryRetry {
	mailbox: Option<(String, u32)>,
	recovery: Recovery,
}

#[derive(Default)]
enum Recovery {
	#[default]
	Normal,
	Group {
		uids: Vec<u32>,
		last: u32,
	},
	Sweep {
		last: u32,
	},
	Background {
		range: Option<(u32, u32)>,
		last: u32,
		candidate: Option<u32>,
	},
}

impl DeliveryRetry {
	pub(crate) fn inbox() -> Self {
		Self {
			mailbox: None,
			recovery: Recovery::Background {
				range: None,
				last: 0,
				candidate: None,
			},
		}
	}

	pub(crate) fn defer(&mut self, isolated: &[u32]) -> Option<u32> {
		let Recovery::Background { range, last, candidate } = &mut self.recovery else {
			return None;
		};
		let first = isolated.first().copied();
		*candidate = isolated.iter().copied().find(|uid| *uid > *last).or(first);
		if first.is_none() {
			*range = None;
		}
		first
	}

	pub(crate) fn candidate(&self) -> Option<(u32, u32)> {
		match (&self.mailbox, &self.recovery) {
			(
				Some((_, validity)),
				Recovery::Background {
					candidate: Some(uid), ..
				},
			) => Some((*validity, *uid)),
			_ => None,
		}
	}

	pub(crate) fn submitted(&mut self, uid: u32) {
		if let Recovery::Background { last, candidate, .. } = &mut self.recovery {
			*last = uid;
			*candidate = None;
		}
	}

	pub(crate) fn select(&mut self, mailbox: &str, validity: u32) {
		if !matches!(&self.mailbox, Some((name, v)) if name == mailbox && *v == validity) {
			self.mailbox = Some((mailbox.into(), validity));
			self.complete();
		}
	}

	/// Partition unaffected and isolated UIDs. Inline recovery rotates
	/// singletons after independent failures; Inbox keeps its tail sorted
	/// for checkpointing and schedules it separately.
	pub(crate) fn order(&self, uids: &mut Vec<u32>) -> usize {
		match &self.recovery {
			Recovery::Normal | Recovery::Background { range: None, .. } => uids.len(),
			Recovery::Background {
				range: Some((low, high)),
				..
			} => {
				let start = uids.partition_point(|uid| uid < low);
				let end = uids.partition_point(|uid| uid <= high);
				uids[start..].rotate_left(end - start);
				uids.len() - (end - start)
			}
			Recovery::Group { uids: failed, last } => {
				let mut isolate = Vec::new();
				uids.retain(|uid| {
					if failed.binary_search(uid).is_ok() {
						isolate.push(*uid);
						false
					} else {
						true
					}
				});
				let batched = uids.len();
				let pivot = isolate.partition_point(|uid| uid <= last);
				isolate.rotate_left(pivot);
				uids.extend(isolate);
				batched
			}
			Recovery::Sweep { last } => {
				let pivot = uids.partition_point(|uid| uid <= last);
				uids.rotate_left(pivot);
				0
			}
		}
	}

	pub(crate) fn lost(&mut self, chunk: &[u32]) {
		// Every FETCH is bounded by the delivery chunk size.
		let last = chunk[0];
		match &mut self.recovery {
			Recovery::Normal => {
				self.recovery = Recovery::Group {
					uids: chunk.to_vec(),
					last,
				}
			}
			Recovery::Group { uids, last: cursor } if chunk.len() == 1 && uids.binary_search(&last).is_ok() => {
				*cursor = last;
			}
			Recovery::Background {
				range, last: cursor, ..
			} => {
				// Give the rest of the group a turn before revisiting its first UID.
				if range.is_none() {
					*cursor = last;
				}
				// Widen only on a new loss, so the live connection can keep
				// delivering newer UIDs without retaining an unbounded UID set.
				let high = chunk[chunk.len() - 1];
				*range = Some(range.map_or((last, high), |(lo, hi)| (lo.min(last), hi.max(high))));
			}
			_ => self.recovery = Recovery::Sweep { last },
		}
	}

	pub(crate) fn complete(&mut self) {
		self.recovery = match self.recovery {
			Recovery::Background { .. } => Recovery::Background {
				range: None,
				last: 0,
				candidate: None,
			},
			_ => Recovery::Normal,
		};
	}
}

pub(crate) fn next_delay(base: Duration, max: Duration) -> Duration {
	base.saturating_mul(2).min(max)
}

pub(crate) fn jittered_delay(base: Duration, min: Duration, max: Duration, sample: u64) -> Duration {
	let spread = base.as_millis() as u64 / 5;
	let offset = sample % (spread + 1);
	let low = base.saturating_sub(Duration::from_millis(spread / 2)).max(min);
	(low + Duration::from_millis(offset)).min(max)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn uid_intervals_never_reverse_or_include_the_next_assignment() {
		assert_eq!(uid_interval(None, Some(1)), Ok(None));
		assert_eq!(uid_interval(None, Some(4)), Ok(Some((1, 3))));
		assert_eq!(uid_interval(Some(20), Some(20)), Ok(None));
		assert_eq!(uid_interval(Some(20), Some(23)), Ok(Some((20, 22))));
		assert_eq!(uid_interval(Some(20), None), Ok(Some((20, u32::MAX))));
		assert!(uid_interval(Some(20), Some(19)).is_err());
		assert!(uid_interval(None, Some(0)).is_err());
	}

	#[test]
	fn delivery_recovery_rotates_past_independent_failures_and_resets_for_a_new_mailbox() {
		let mut retry = DeliveryRetry::default();
		retry.select("Sent", 7);
		retry.lost(&[20, 21]);
		let mut uids = vec![20, 21, 22, 23, 24];
		assert_eq!(retry.order(&mut uids), 3);
		assert_eq!(uids, [22, 23, 24, 21, 20]);

		retry.lost(&[22, 23]);
		uids.sort_unstable();
		assert_eq!(retry.order(&mut uids), 0);
		assert_eq!(uids, [23, 24, 20, 21, 22]);

		retry.lost(&[23]);
		uids.sort_unstable();
		assert_eq!(retry.order(&mut uids), 0);
		assert_eq!(uids, [24, 20, 21, 22, 23]);

		retry.select("Sent2", 7);
		uids.sort_unstable();
		assert_eq!(retry.order(&mut uids), 5);
		assert_eq!(uids, [20, 21, 22, 23, 24]);
	}

	#[test]
	fn inbox_recovery_keeps_the_gap_and_rotates_pending_uids() {
		let mut retry = DeliveryRetry::inbox();
		retry.select("INBOX", 7);
		retry.lost(&[20, 21]);
		let mut uids = vec![19, 20, 21, 22];
		let batched = retry.order(&mut uids);
		assert_eq!(uids, [19, 22, 20, 21]);
		assert_eq!(retry.defer(&uids[batched..]), Some(20));
		assert_eq!(retry.candidate(), Some((7, 21)));
		retry.submitted(21);
		assert_eq!(retry.defer(&uids[batched..]), Some(20));
		assert_eq!(retry.candidate(), Some((7, 20)));

		retry.select("INBOX", 8);
		assert_eq!(retry.candidate(), None);
		assert_eq!(retry.order(&mut uids), 4);
	}

	#[test]
	fn delays_double_until_their_own_ceiling() {
		let secs = Duration::from_secs;
		assert_eq!(next_delay(POLL_MIN, POLL_MAX), secs(30));
		assert_eq!(next_delay(secs(30), POLL_MAX), secs(60));
		assert_eq!(next_delay(POLL_MAX, POLL_MAX), secs(60));
		assert_eq!(next_delay(MIN_BACKOFF, MAX_BACKOFF), secs(4));
		assert_eq!(next_delay(secs(256), MAX_BACKOFF), secs(300));
	}

	#[test]
	fn jitter_spreads_delays_without_exceeding_the_bounds() {
		let secs = Duration::from_secs;
		assert_eq!(jittered_delay(POLL_MIN, POLL_MIN, POLL_MAX, 0), secs(15));
		assert_eq!(jittered_delay(POLL_MIN, POLL_MIN, POLL_MAX, 3_000), secs(18));
		assert_eq!(jittered_delay(secs(30), POLL_MIN, POLL_MAX, 0), secs(27));
		assert_eq!(jittered_delay(secs(30), POLL_MIN, POLL_MAX, 6_000), secs(33));
		assert_eq!(jittered_delay(POLL_MAX, POLL_MIN, POLL_MAX, 12_000), secs(60));
		assert_eq!(jittered_delay(MIN_BACKOFF, MIN_BACKOFF, MAX_BACKOFF, 0), secs(2));
		assert_eq!(jittered_delay(MAX_BACKOFF, MIN_BACKOFF, MAX_BACKOFF, 60_000), secs(300));
	}
}
