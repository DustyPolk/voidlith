//! Pure-CPU single-line Unicode text editor (`TextField`) for save-slot names, player names,
//! and search boxes (SPEC.md section 16.1).

use crate::input::{Input, Key};
use crate::sim::StateHash;

/// Pure-CPU single-line UTF-8 text buffer with char-boundary cursor navigation, backspace,
/// delete, home, end, and optional character-count limit.
///
/// Designed for deterministic fixed-tick gameplay and menu entry: feed a tick's `Input` into
/// [`TextField::update`] so recorded sessions and Bug Reports replay identical edits.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct TextField {
    text: String,
    /// Cursor position in UTF-8 bytes within `text`.
    /// Always satisfies `cursor <= text.len()` and `text.is_char_boundary(cursor)`.
    cursor: usize,
    /// Maximum length in Unicode scalar values (`char`s). `None` means unlimited.
    max_chars: Option<usize>,
}

impl Clone for TextField {
    fn clone(&self) -> Self {
        Self {
            text: self.text.clone(),
            cursor: self.cursor,
            max_chars: self.max_chars,
        }
    }

    fn clone_from(&mut self, source: &Self) {
        self.text.clone_from(&source.text);
        self.cursor = source.cursor;
        self.max_chars = source.max_chars;
    }
}

impl AsRef<str> for TextField {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

impl TextField {
    /// Creates an empty text field with no length limit.
    pub const fn new() -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            max_chars: None,
        }
    }

    /// Creates an empty text field allowing at most `max_chars` Unicode characters.
    pub const fn with_max_chars(max_chars: usize) -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            max_chars: Some(max_chars),
        }
    }

    /// The current UTF-8 text content.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Alias for [`TextField::text`].
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Returns `true` when the text field contains no characters.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Number of Unicode characters (`char`s) currently stored.
    pub fn char_count(&self) -> usize {
        self.text.chars().count()
    }

    /// Current cursor offset in UTF-8 bytes within [`TextField::text`].
    /// Always lies on a valid UTF-8 character boundary in `0..=self.text().len()`.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Current cursor position counted in Unicode characters from the start.
    pub fn cursor_char(&self) -> usize {
        self.text[..self.cursor].chars().count()
    }

    /// Text strictly before the cursor (for drawing a caret or inline IME composition).
    pub fn before_cursor(&self) -> &str {
        &self.text[..self.cursor]
    }

    /// Text at and after the cursor.
    pub fn after_cursor(&self) -> &str {
        &self.text[self.cursor..]
    }

    /// Configured maximum length in Unicode characters, or `None` if unlimited.
    pub fn max_chars(&self) -> Option<usize> {
        self.max_chars
    }

    /// Updates the maximum length in Unicode characters. If the current text exceeds the new
    /// limit, it is truncated on a UTF-8 character boundary and the cursor is clamped.
    pub fn set_max_chars(&mut self, max_chars: Option<usize>) {
        self.max_chars = max_chars;
        if let Some(limit) = max_chars
            && let Some((byte_end, _)) = self.text.char_indices().nth(limit)
        {
            self.text.truncate(byte_end);
            self.cursor = self.cursor.min(byte_end);
        }
    }

    /// Replaces the text content (stripping control characters and enforcing `max_chars`)
    /// and moves the cursor to the end.
    pub fn set_text(&mut self, text: &str) {
        self.text.clear();
        self.cursor = 0;
        self.insert(text);
    }

    /// Clears the text and resets the cursor to 0, retaining existing buffer capacity.
    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    /// Inserts non-control UTF-8 characters from `s` at the cursor, stopping cleanly at
    /// `max_chars`. Returns `true` if at least one character was inserted.
    pub fn insert(&mut self, s: &str) -> bool {
        if s.is_empty() {
            return false;
        }
        let mut remaining = match self.max_chars {
            Some(limit) => {
                let rem = limit.saturating_sub(self.text.chars().count());
                if rem == 0 {
                    return false;
                }
                Some(rem)
            }
            None => None,
        };
        let mut inserted = false;
        let at_end = self.cursor == self.text.len();
        for c in s.chars().filter(|c| !c.is_control()) {
            if let Some(rem) = &mut remaining {
                if *rem == 0 {
                    break;
                }
                *rem -= 1;
            }
            if at_end {
                self.text.push(c);
                self.cursor = self.text.len();
            } else {
                self.text.insert(self.cursor, c);
                self.cursor += c.len_utf8();
            }
            inserted = true;
        }
        inserted
    }

    /// Deletes the Unicode character immediately before the cursor. Returns `true` if deleted.
    pub fn backspace(&mut self) -> bool {
        let Some((prev, _)) = self.text[..self.cursor].char_indices().next_back() else {
            return false;
        };
        self.text.drain(prev..self.cursor);
        self.cursor = prev;
        true
    }

    /// Deletes the Unicode character immediately at the cursor. Returns `true` if deleted.
    pub fn delete(&mut self) -> bool {
        let Some(c) = self.text[self.cursor..].chars().next() else {
            return false;
        };
        self.text.drain(self.cursor..self.cursor + c.len_utf8());
        true
    }

    /// Moves the cursor one Unicode character left. Returns `true` if the cursor moved.
    pub fn move_left(&mut self) -> bool {
        let Some((prev, _)) = self.text[..self.cursor].char_indices().next_back() else {
            return false;
        };
        self.cursor = prev;
        true
    }

    /// Moves the cursor one Unicode character right. Returns `true` if the cursor moved.
    pub fn move_right(&mut self) -> bool {
        let Some(c) = self.text[self.cursor..].chars().next() else {
            return false;
        };
        self.cursor += c.len_utf8();
        true
    }

    /// Moves the cursor to the start of the line. Returns `true` if the cursor moved.
    pub fn move_home(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.cursor = 0;
        true
    }

    /// Moves the cursor to the end of the line. Returns `true` if the cursor moved.
    pub fn move_end(&mut self) -> bool {
        if self.cursor == self.text.len() {
            return false;
        }
        self.cursor = self.text.len();
        true
    }

    /// Moves the cursor to character index `char_index` (clamped to [`TextField::char_count`]).
    pub fn set_cursor_char(&mut self, char_index: usize) {
        self.cursor = self.text.char_indices().nth(char_index).map_or(self.text.len(), |(i, _)| i);
    }

    /// Applies one tick of `Input` to this text field in deterministic order:
    /// navigation (`Home`, `End`, `Left`, `Right`), deletion (`Backspace`, `Delete`),
    /// then committed text insertion (`input.text()`).
    ///
    /// Returns `true` if the text or cursor changed. Performs zero allocations when idle.
    pub fn update(&mut self, input: &Input) -> bool {
        let mut changed = false;
        if input.key_pressed(Key::Home) {
            changed |= self.move_home();
        }
        if input.key_pressed(Key::End) {
            changed |= self.move_end();
        }
        if input.key_pressed(Key::Left) {
            changed |= self.move_left();
        }
        if input.key_pressed(Key::Right) {
            changed |= self.move_right();
        }
        if input.key_pressed(Key::Backspace) {
            changed |= self.backspace();
        }
        if input.key_pressed(Key::Delete) {
            changed |= self.delete();
        }
        let text = input.text();
        if !text.is_empty() {
            changed |= self.insert(text);
        }
        changed
    }

    /// Hashes text content, cursor position, and length limit into `hash` for deterministic checks.
    pub fn hash_into(&self, hash: &mut StateHash) {
        hash.write(&(self.text.len() as u64).to_le_bytes());
        hash.write(self.text.as_bytes());
        hash.write(&(self.cursor as u64).to_le_bytes());
        hash.write(&(self.max_chars.map_or(u64::MAX, |n| n as u64)).to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_text_field_update_does_not_allocate() {
        let mut input = Input::default();
        let mut field = TextField::with_max_chars(32);
        field.set_text("Ünï 名前");
        input.begin_tick();
        let _ = field.update(&input);

        let before = crate::test_alloc::alloc_count();
        for _ in 0..200 {
            input.begin_tick();
            assert!(!field.update(&input));
        }
        let after = crate::test_alloc::alloc_count();
        assert_eq!(after - before, 0, "idle TextField::update allocated {} times", after - before);
    }

    #[test]
    fn set_text_clear_and_set_cursor_char_maintain_utf8_invariants() {
        let mut f = TextField::with_max_chars(4);
        f.set_text("Ünï 名前");
        assert_eq!(f.text(), "Ünï ");
        assert_eq!((f.cursor(), f.cursor_char()), (6, 4));
        f.set_cursor_char(2);
        assert_eq!((f.before_cursor(), f.after_cursor()), ("Ün", "ï "));
        f.set_cursor_char(99);
        assert_eq!((f.cursor(), f.cursor_char()), (6, 4));
        f.clear();
        assert!(f.is_empty() && f.cursor() == 0 && f.as_ref() == "");
    }
}
