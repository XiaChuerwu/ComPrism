use std::collections::VecDeque;

use crate::config::BufferPolicy;
use crate::session::events::{unix_timestamp_ms, LogEntry, LogKind, LogReadResult};

/// Strictly bounded in-memory log ring buffer enforcing BOTH line count and
/// total byte caps per board.
///
/// Invariants after every `push`:
/// - `self.entries.len() <= self.policy.max_lines`
/// - `self.total_bytes <= self.policy.max_bytes`
/// - Every `entry.text.len() <= self.policy.max_single_line_bytes.min(self.policy.max_bytes)`
/// - `seq` is strictly monotonic starting at `1` and never resets on [`Self::clear`].
#[derive(Debug)]
pub struct BoundedRingBuffer {
    entries: VecDeque<LogEntry>,
    total_bytes: usize,
    next_seq: u64,
    policy: BufferPolicy,
}

impl BoundedRingBuffer {
    /// Creates an empty ring buffer governed by `policy`.
    #[must_use]
    pub fn new(policy: BufferPolicy) -> Self {
        Self {
            entries: VecDeque::new(),
            total_bytes: 0,
            next_seq: 1,
            policy,
        }
    }

    /// Returns the active buffer policy.
    #[must_use]
    pub const fn policy(&self) -> &BufferPolicy {
        &self.policy
    }

    /// Returns the number of currently retained log entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` if no entries are currently retained.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the sum of `entry.text.len()` across all retained entries.
    #[must_use]
    pub const fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    /// Returns the highest sequence number assigned so far (`0` before first push).
    #[must_use]
    pub const fn latest_seq(&self) -> u64 {
        self.next_seq.saturating_sub(1)
    }

    /// Appends a new entry with the current Unix timestamp, truncating `text`
    /// at a valid UTF-8 boundary and evicting oldest entries to uphold both
    /// `max_lines` and `max_bytes`.
    pub fn push(&mut self, kind: LogKind, text: impl AsRef<str>) -> LogEntry {
        self.push_with_timestamp(kind, text, unix_timestamp_ms())
    }

    /// Appends a new entry with an explicit millisecond timestamp.
    pub fn push_with_timestamp(
        &mut self,
        kind: LogKind,
        text: impl AsRef<str>,
        timestamp_ms: u64,
    ) -> LogEntry {
        let max_entry_bytes = self.policy.max_single_line_bytes.min(self.policy.max_bytes);
        let truncated_text = truncate_utf8_bytes(text.as_ref(), max_entry_bytes);

        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);

        let entry = LogEntry {
            seq,
            timestamp_ms,
            kind,
            text: truncated_text,
        };

        if self.policy.max_lines == 0 || self.policy.max_bytes == 0 {
            return entry;
        }

        self.total_bytes = self.total_bytes.saturating_add(entry.text.len());
        self.entries.push_back(entry.clone());
        self.evict_excess();

        entry
    }

    /// Returns up to `limit` most recent entries in ascending `seq` order.
    #[must_use]
    pub fn read_tail(&self, limit: usize) -> LogReadResult {
        self.read_tail_filtered(limit, false)
    }

    /// Returns up to `limit` most recent entries in ascending `seq` order,
    /// optionally excluding raw serial `RxData` entries (`events_only = true`).
    #[must_use]
    pub fn read_tail_filtered(&self, limit: usize, events_only: bool) -> LogReadResult {
        let latest_seq = self.latest_seq();
        if limit == 0 || self.entries.is_empty() {
            return LogReadResult {
                entries: Vec::new(),
                latest_seq,
                truncated: false,
            };
        }

        if !events_only {
            let count = limit.min(self.entries.len());
            let skip = self.entries.len() - count;
            let entries = self.entries.iter().skip(skip).cloned().collect();
            return LogReadResult {
                entries,
                latest_seq,
                truncated: false,
            };
        }

        let mut entries: Vec<LogEntry> = self
            .entries
            .iter()
            .rev()
            .filter(|entry| entry.kind != LogKind::RxData)
            .take(limit)
            .cloned()
            .collect();
        entries.reverse();
        LogReadResult {
            entries,
            latest_seq,
            truncated: false,
        }
    }

    /// Returns up to `limit` entries strictly newer than `since_seq` in ascending
    /// `seq` order.
    ///
    /// Sets `truncated = true` when at least one entry after `since_seq` was
    /// already evicted or cleared before the oldest retained entry.
    #[must_use]
    pub fn read_since(&self, since_seq: u64, limit: usize) -> LogReadResult {
        self.read_since_filtered(since_seq, limit, false)
    }

    /// Returns up to `limit` entries strictly newer than `since_seq` in ascending
    /// `seq` order, optionally excluding raw serial `RxData` entries (`events_only = true`).
    #[must_use]
    pub fn read_since_filtered(
        &self,
        since_seq: u64,
        limit: usize,
        events_only: bool,
    ) -> LogReadResult {
        let latest_seq = self.latest_seq();

        let truncated = match self.entries.front() {
            Some(oldest) => since_seq.saturating_add(1) < oldest.seq,
            None => since_seq < latest_seq,
        };

        if limit == 0 || self.entries.is_empty() || since_seq >= latest_seq {
            return LogReadResult {
                entries: Vec::new(),
                latest_seq,
                truncated,
            };
        }

        let entries = self
            .entries
            .iter()
            .filter(|entry| {
                entry.seq > since_seq && (!events_only || entry.kind != LogKind::RxData)
            })
            .take(limit)
            .cloned()
            .collect();

        LogReadResult {
            entries,
            latest_seq,
            truncated,
        }
    }

    /// Clears all retained entries and resets `total_bytes` to `0` while keeping
    /// `next_seq` strictly monotonic.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
    }

    /// Updates the buffer policy and immediately evicts oldest entries if the
    /// new bounds are tighter than current usage.
    pub fn update_policy(&mut self, policy: BufferPolicy) {
        self.policy = policy;
        self.evict_excess();
    }

    fn evict_excess(&mut self) {
        while self.entries.len() > self.policy.max_lines || self.total_bytes > self.policy.max_bytes
        {
            if let Some(evicted) = self.entries.pop_front() {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.text.len());
            } else {
                self.total_bytes = 0;
                break;
            }
        }
    }
}

/// Truncates `text` to at most `max_bytes` bytes without splitting a multi-byte
/// UTF-8 code point.
#[must_use]
pub fn truncate_utf8_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// Streaming RX byte-to-line splitter that handles `\n` / `\r\n`, bounds partial
/// line growth to `max_single_line_bytes`, and supports idle partial flushing so
/// prompts and `top` frames without a trailing `\n` become visible promptly.
#[derive(Debug)]
pub struct LineAssembler {
    partial: Vec<u8>,
    max_single_line_bytes: usize,
}

impl LineAssembler {
    /// Creates a new line assembler with the given single-line byte cap.
    #[must_use]
    pub fn new(max_single_line_bytes: usize) -> Self {
        let cap = max_single_line_bytes.max(1);
        Self {
            partial: Vec::with_capacity(cap.min(256)),
            max_single_line_bytes: cap,
        }
    }

    /// Returns `true` if partial bytes are buffered awaiting `\n` or idle flush.
    #[must_use]
    pub fn has_partial(&self) -> bool {
        !self.partial.is_empty()
    }

    /// Feeds raw RX bytes and returns any completed lines (or forced-flushed
    /// lines that hit `max_single_line_bytes`).
    pub fn push_bytes(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut lines = Vec::new();
        for &b in bytes {
            if b == b'\n' {
                if self.partial.last() == Some(&b'\r') {
                    self.partial.pop();
                }
                let line = self.decode_and_clear_partial();
                lines.push(line);
                continue;
            }

            self.partial.push(b);
            if self.partial.len() >= self.max_single_line_bytes {
                let line = self.decode_and_clear_partial();
                lines.push(line);
            }
        }
        lines
    }

    /// Flushes any buffered partial line (typically invoked after a 150ms RX idle
    /// gap or on serial disconnect). Returns `None` if empty (or only `\r`).
    pub fn flush_partial(&mut self) -> Option<String> {
        if self.partial.is_empty() {
            return None;
        }
        while self.partial.last() == Some(&b'\r') {
            self.partial.pop();
        }
        if self.partial.is_empty() {
            return None;
        }
        Some(self.decode_and_clear_partial())
    }

    fn decode_and_clear_partial(&mut self) -> String {
        let decoded = String::from_utf8_lossy(&self.partial);
        let bounded = truncate_utf8_bytes(&decoded, self.max_single_line_bytes);
        self.partial.clear();
        bounded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_utf8_cleanly_at_character_boundaries() {
        // Each Chinese character is 3 bytes in UTF-8: "棱镜串口" = 12 bytes
        let text = "棱镜串口";
        assert_eq!(truncate_utf8_bytes(text, 12), "棱镜串口");
        assert_eq!(truncate_utf8_bytes(text, 10), "棱镜串");
        assert_eq!(truncate_utf8_bytes(text, 5), "棱");
        assert_eq!(truncate_utf8_bytes(text, 2), "");
        assert_eq!(truncate_utf8_bytes(text, 0), "");
    }

    #[test]
    fn enforces_max_lines_and_max_bytes_with_monotonic_seq_and_clear() {
        let policy = BufferPolicy {
            max_lines: 5,
            max_bytes: 30,
            max_single_line_bytes: 12,
        };
        let mut buf = BoundedRingBuffer::new(policy);

        // Push a 20-byte line -> truncated to 12 bytes
        let e1 = buf.push_with_timestamp(LogKind::RxData, "0123456789abcdefghij", 100);
        assert_eq!(e1.seq, 1);
        assert_eq!(e1.text, "0123456789ab");
        assert_eq!(buf.total_bytes(), 12);

        // Push 3 more 10-byte lines -> total 42 > 30, oldest entries evicted
        let e2 = buf.push_with_timestamp(LogKind::RxData, "aaaaaaaaaa", 101);
        let e3 = buf.push_with_timestamp(LogKind::RxData, "bbbbbbbbbb", 102);
        let e4 = buf.push_with_timestamp(LogKind::RxData, "cccccccccc", 103);
        assert_eq!((e2.seq, e3.seq, e4.seq), (2, 3, 4));
        assert!(buf.total_bytes() <= 30);
        assert_eq!(buf.len(), 3);

        // `read_since(0, 10)` detects eviction of seq 1
        let r0 = buf.read_since(0, 10);
        assert!(r0.truncated);
        assert_eq!(r0.latest_seq, 4);
        assert_eq!(
            r0.entries.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![2, 3, 4]
        );

        // `read_since(1, 10)` expects seq 2 next, which IS present -> not truncated!
        let r1 = buf.read_since(1, 10);
        assert!(!r1.truncated);
        assert_eq!(
            r1.entries.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![2, 3, 4]
        );

        // `clear()` clears retained items & bytes without resetting `next_seq`
        buf.clear();
        assert!(buf.is_empty());
        assert_eq!(buf.total_bytes(), 0);
        assert_eq!(buf.latest_seq(), 4);

        let r_after_clear = buf.read_since(2, 10);
        assert!(r_after_clear.truncated);
        assert!(r_after_clear.entries.is_empty());

        let e5 = buf.push_with_timestamp(LogKind::StateChange, "ok", 104);
        assert_eq!(e5.seq, 5);
        assert_eq!(buf.latest_seq(), 5);
    }

    #[test]
    fn line_assembler_splits_crlf_lf_caps_long_lines_and_flushes_prompts() {
        let mut asm = LineAssembler::new(8);
        assert_eq!(
            asm.push_bytes(b"hello\r\nworld\nroot@rv# "),
            vec![
                "hello".to_string(),
                "world".to_string(),
                "root@rv#".to_string()
            ]
        );
        // Remaining " " is in partial
        assert!(asm.has_partial());
        assert_eq!(asm.flush_partial(), Some(" ".to_string()));
        assert!(!asm.has_partial());

        // Prompt without newline flushes cleanly on idle timer
        let mut asm2 = LineAssembler::new(64);
        assert!(asm2.push_bytes(b"root@rv1106:~# ").is_empty());
        assert!(asm2.has_partial());
        assert_eq!(asm2.flush_partial(), Some("root@rv1106:~# ".to_string()));
        assert!(!asm2.has_partial());
    }
}
