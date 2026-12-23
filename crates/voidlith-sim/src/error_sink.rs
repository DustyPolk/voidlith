//! Reusable bounded error buffer (Rule R10) shared across assets, shaders, scripts, and tuning.

/// What happens when an [`ErrorSink`] is already at its cap.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub enum Overflow {
    /// Keep the earliest messages; ignore new ones once full.
    DropNew,
    /// Evict the oldest message so the newest ones stay visible.
    DropOldest,
}

/// A bounded list of error messages (Rule R10), optionally tagged by owner/source so a subsystem
/// can remove earlier messages for a file or component once it recovers.
#[doc(hidden)]
pub struct ErrorSink {
    cap: usize,
    overflow: Overflow,
    messages: Vec<String>,
    tags: Vec<String>,
    seqs: Vec<u64>,
    pushed: u64,
}

impl ErrorSink {
    pub const fn new(cap: usize, overflow: Overflow) -> Self {
        Self { cap, overflow, messages: Vec::new(), tags: Vec::new(), seqs: Vec::new(), pushed: 0 }
    }

    /// A sink that keeps nothing, for a build that has no such messages.
    pub fn none() -> &'static ErrorSink {
        static NONE: ErrorSink = ErrorSink::new(0, Overflow::DropNew);
        &NONE
    }

    pub fn with_capacity(cap: usize, overflow: Overflow) -> Self {
        Self { cap, overflow, messages: Vec::with_capacity(cap), tags: Vec::new(), seqs: Vec::with_capacity(cap), pushed: 0 }
    }

    fn make_room(&mut self) -> bool {
        self.pushed += 1;
        if self.cap == 0 {
            return false;
        }
        if self.messages.len() < self.cap {
            return true;
        }
        match self.overflow {
            Overflow::DropNew => false,
            Overflow::DropOldest => {
                self.messages.remove(0);
                self.seqs.remove(0);
                if !self.tags.is_empty() {
                    self.tags.remove(0);
                }
                true
            }
        }
    }

    pub fn push(&mut self, message: String) {
        if !self.make_room() {
            return;
        }
        self.messages.push(message);
        self.seqs.push(self.pushed);
        if !self.tags.is_empty() {
            self.tags.push(String::new());
        }
    }

    pub fn push_tagged(&mut self, tag: &str, message: String) {
        if !self.make_room() {
            return;
        }
        if self.tags.len() < self.messages.len() {
            self.tags.resize_with(self.messages.len(), String::new);
        }
        self.messages.push(message);
        self.seqs.push(self.pushed);
        self.tags.push(tag.to_string());
    }

    pub fn clear_tag(&mut self, tag: &str) {
        if self.tags.is_empty() {
            return;
        }
        let mut i = 0;
        while i < self.messages.len() {
            if self.tags[i] == tag {
                self.messages.remove(i);
                self.seqs.remove(i);
                self.tags.remove(i);
            } else {
                i += 1;
            }
        }
    }

    pub fn messages(&self) -> &[String] {
        &self.messages
    }

    pub fn clear(&mut self) {
        self.messages.clear();
        self.seqs.clear();
        self.tags.clear();
    }

    pub fn take(&mut self) -> Vec<String> {
        self.tags.clear();
        self.seqs.clear();
        std::mem::take(&mut self.messages)
    }

    /// How many messages have been pushed in all, kept or not. A mark for `since`.
    pub fn pushed(&self) -> u64 {
        self.pushed
    }

    /// The messages still held that were pushed after `mark`, oldest first. No allocation.
    pub fn since(&self, mark: u64) -> impl Iterator<Item = &str> {
        self.messages.iter().zip(&self.seqs).filter(move |(_, seq)| **seq > mark).map(|(m, _)| m.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_new_keeps_earliest_messages_up_to_cap() {
        let mut sink = ErrorSink::new(3, Overflow::DropNew);
        for i in 0..5 {
            sink.push(format!("err-{i}"));
        }
        assert_eq!(sink.messages(), &["err-0", "err-1", "err-2"]);
        let taken = sink.take();
        assert_eq!(taken, vec!["err-0", "err-1", "err-2"]);
        assert!(sink.messages().is_empty());
    }

    #[test]
    fn drop_oldest_evicts_earliest_messages_and_preserves_tag_alignment() {
        let mut sink = ErrorSink::new(3, Overflow::DropOldest);
        sink.push_tagged("a.wgsl", "a-1".into());
        sink.push_tagged("b.wgsl", "b-1".into());
        sink.push_tagged("a.wgsl", "a-2".into());
        sink.push_tagged("c.wgsl", "c-1".into());
        assert_eq!(sink.messages(), &["b-1", "a-2", "c-1"]);

        sink.clear_tag("a.wgsl");
        assert_eq!(sink.messages(), &["b-1", "c-1"]);

        sink.clear_tag("b.wgsl");
        assert_eq!(sink.messages(), &["c-1"]);
    }

    #[test]
    fn mixed_untagged_and_tagged_messages_clear_only_matching_tag() {
        let mut sink = ErrorSink::new(8, Overflow::DropNew);
        sink.push("runtime warning".into());
        sink.push_tagged("tuning_file", "tuning file: bad bloom".into());
        sink.push("second warning".into());
        sink.push_tagged("tuning_file", "tuning file: bad dither".into());

        sink.clear_tag("tuning_file");
        assert_eq!(sink.messages(), &["runtime warning", "second warning"]);
    }

    #[test]
    fn clear_empties_messages_and_tags() {
        let mut sink = ErrorSink::with_capacity(4, Overflow::DropNew);
        sink.push_tagged("owner", "first".into());
        sink.clear();
        assert!(sink.messages().is_empty());
        sink.push_tagged("other", "second".into());
        sink.clear_tag("owner");
        assert_eq!(sink.messages(), &["second"]);
    }

    #[test]
    fn error_sink_marks_survive_a_full_ring() {
        let mut sink = ErrorSink::new(3, Overflow::DropOldest);
        for i in 0..5 {
            sink.push_tagged(if i % 2 == 0 { "even" } else { "odd" }, format!("m{i}"));
        }
        assert_eq!(sink.pushed(), 5);
        assert_eq!(sink.since(0).collect::<Vec<_>>(), ["m2", "m3", "m4"]);
        let mark = sink.pushed();
        assert_eq!(sink.since(mark).count(), 0);
        sink.push("m5".into());
        sink.push("m6".into());
        assert_eq!(sink.since(mark).collect::<Vec<_>>(), ["m5", "m6"], "the ring evicted old lines and the mark still names the new ones");
        sink.clear_tag("even");
        assert_eq!(sink.since(mark).count(), 2, "a line removed from the middle moves no other line across the mark");
        assert_eq!(sink.take(), ["m5", "m6"]);
        assert_eq!(sink.since(mark).count(), 0, "taking leaves the count as it was");
        assert_eq!(sink.pushed(), 7);
    }

    #[test]
    fn a_full_drop_new_sink_still_counts_what_it_refused() {
        let mut sink = ErrorSink::new(2, Overflow::DropNew);
        for i in 0..4 {
            sink.push(format!("m{i}"));
        }
        assert_eq!(sink.pushed(), 4);
        assert_eq!(sink.since(1).collect::<Vec<_>>(), ["m1"]);
        let mut none = ErrorSink::new(0, Overflow::DropNew);
        none.push("x".into());
        assert_eq!((none.pushed(), none.since(0).count()), (1, 0));
    }

    #[test]
    fn empty_take_does_not_allocate() {
        let mut sink = ErrorSink::new(8, Overflow::DropNew);
        let before = crate::test_alloc::alloc_count();
        let out = sink.take();
        let after = crate::test_alloc::alloc_count();
        assert!(out.is_empty());
        assert_eq!(after - before, 0, "taking from an empty ErrorSink must not allocate");
    }
}
