//! Pure-CPU seam tests for `TextField` Unicode editing, cursor movement, length limits,
//! and direct `Input` integration (SPEC.md section 16.1).

use voidlith_sim::input::{Input, Key, TextField};
use voidlith_sim::sim::StateHash;

#[test]
fn unicode_insertion_cursor_motion_backspace_delete_home_end() {
    let mut f = TextField::new();
    assert_eq!(f.text(), "");
    assert!(f.is_empty());
    assert_eq!((f.cursor(), f.cursor_char(), f.char_count()), (0, 0, 0));
    assert_eq!((f.before_cursor(), f.after_cursor()), ("", ""));

    // Insert multi-byte Unicode text: Ü (2B), n (1B), ï (2B), ' ' (1B), 名 (3B), 前 (3B) = 12 bytes, 6 chars.
    assert!(f.insert("Ünï 名前"));
    assert_eq!(f.text(), "Ünï 名前");
    assert!(!f.is_empty());
    assert_eq!((f.cursor(), f.cursor_char(), f.char_count()), (12, 6, 6));
    assert_eq!((f.before_cursor(), f.after_cursor()), ("Ünï 名前", ""));

    // Move right at end does nothing.
    assert!(!f.move_right());

    // Move left across multi-byte CJK characters.
    assert!(f.move_left()); // before 前
    assert_eq!((f.cursor(), f.cursor_char()), (9, 5));
    assert_eq!((f.before_cursor(), f.after_cursor()), ("Ünï 名", "前"));

    assert!(f.move_left()); // before 名
    assert_eq!((f.cursor(), f.cursor_char()), (6, 4));
    assert_eq!((f.before_cursor(), f.after_cursor()), ("Ünï ", "名前"));

    // Insert in the middle of the string.
    assert!(f.insert("★"));
    assert_eq!(f.text(), "Ünï ★名前");
    assert_eq!((f.before_cursor(), f.after_cursor()), ("Ünï ★", "名前"));
    assert_eq!(f.char_count(), 7);

    // Backspace deletes the multi-byte char before cursor (★).
    assert!(f.backspace());
    assert_eq!(f.text(), "Ünï 名前");
    assert_eq!((f.before_cursor(), f.after_cursor()), ("Ünï ", "名前"));

    // Delete removes the multi-byte char at cursor (名).
    assert!(f.delete());
    assert_eq!(f.text(), "Ünï 前");
    assert_eq!((f.before_cursor(), f.after_cursor()), ("Ünï ", "前"));

    // Home moves to byte 0; backspace and move_left at start do nothing.
    assert!(f.move_home());
    assert!(!f.move_home());
    assert!(!f.move_left());
    assert!(!f.backspace());
    assert_eq!((f.cursor(), f.cursor_char()), (0, 0));
    assert_eq!((f.before_cursor(), f.after_cursor()), ("", "Ünï 前"));

    // Delete at home deletes 2-byte 'Ü'.
    assert!(f.delete());
    assert_eq!(f.text(), "nï 前");
    assert_eq!(f.cursor(), 0);

    // Re-insert 'Ü' at home, move right twice, then End.
    assert!(f.insert("Ü"));
    assert_eq!(f.text(), "Ünï 前");
    assert_eq!((f.cursor(), f.cursor_char()), (2, 1));
    assert!(f.move_right());
    assert_eq!((f.cursor(), f.cursor_char()), (3, 2));
    assert!(f.move_end());
    assert!(!f.move_end());
    assert!(!f.delete());
    assert_eq!((f.cursor(), f.cursor_char()), (f.text().len(), 5));
}

#[test]
fn length_limits_count_unicode_chars_and_strip_controls() {
    let mut f = TextField::with_max_chars(6);
    assert_eq!(f.max_chars(), Some(6));

    // Control characters are stripped and do not consume character budget.
    assert!(f.insert("Ün\r\nï \t名前EXTRA"));
    assert_eq!(f.text(), "Ünï 名前");
    assert_eq!(f.char_count(), 6);
    assert!(!f.insert("X"), "at limit: further inserts are rejected");

    // Backspace frees a slot, allowing another multi-byte character.
    assert!(f.backspace());
    assert_eq!(f.text(), "Ünï 名");
    assert!(f.insert("字"));
    assert_eq!(f.text(), "Ünï 名字");
    assert_eq!(f.char_count(), 6);

    // Tightening max_chars truncates cleanly on a char boundary and clamps cursor.
    f.set_max_chars(Some(3));
    assert_eq!(f.text(), "Ünï");
    assert_eq!((f.cursor(), f.cursor_char(), f.char_count()), (5, 3, 3));

    // Zero limit accepts nothing.
    let mut zero = TextField::with_max_chars(0);
    assert!(!zero.insert("abc"));
    assert_eq!(zero.text(), "");
}

#[test]
fn text_field_updates_directly_from_input_and_hashes_deterministically() {
    let mut input = Input::default();
    let mut field = TextField::with_max_chars(16);

    // Tick 1: type Ünï 名前
    input.type_text("Ünï 名前");
    input.begin_tick();
    assert!(field.update(&input));
    assert_eq!(field.text(), "Ünï 名前");
    assert_eq!(field.cursor_char(), 6);

    // Tick 2: idle -> no change
    input.begin_tick();
    assert!(!field.update(&input));

    // Tick 3: Left + Backspace -> moves before 前 and deletes 名
    input.set_key(Key::Left, true);
    input.set_key(Key::Backspace, true);
    input.begin_tick();
    assert!(field.update(&input));
    assert_eq!(field.text(), "Ünï 前");
    assert_eq!(field.cursor_char(), 4);

    // Tick 4: Home + Delete -> deletes Ü; then insert 'A'
    input.set_key(Key::Left, false);
    input.set_key(Key::Backspace, false);
    input.set_key(Key::Home, true);
    input.set_key(Key::Delete, true);
    input.type_text("A");
    input.begin_tick();
    assert!(field.update(&input));
    assert_eq!(field.text(), "Anï 前");
    assert_eq!(field.cursor_char(), 1);

    // Tick 5: End + type '!'
    input.set_key(Key::Home, false);
    input.set_key(Key::Delete, false);
    input.set_key(Key::End, true);
    input.type_text("!");
    input.begin_tick();
    assert!(field.update(&input));
    assert_eq!(field.text(), "Anï 前!");
    assert_eq!(field.cursor_char(), 6);

    // Deterministic hashing captures text, cursor, and limit.
    let hash_of = |tf: &TextField| {
        let mut h = StateHash::new();
        tf.hash_into(&mut h);
        h.finish()
    };
    let h1 = hash_of(&field);
    let mut clone = field.clone();
    assert_eq!(hash_of(&clone), h1);
    clone.move_left();
    assert_ne!(hash_of(&clone), h1, "cursor position changes hash");
}
