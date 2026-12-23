const READ: &str = "literal characters, the escapes \\d \\w \\. \\- \\\\, [classes], (groups), * + ? on one atom but * and + not on a group that holds a repeat, and a leading ^ and a trailing $";

/// A compiled pattern with exactly two capture groups.
#[derive(Debug)]
pub(super) struct Pattern {
    nodes: Vec<Node>,
}

#[derive(Debug)]
enum Atom {
    Char(char),
    Class(Class),
    Group(usize, Vec<Node>),
}

#[derive(Debug)]
struct Node {
    atom: Atom,
    min: usize,
    unbounded: bool,
}

#[derive(Debug)]
struct Class {
    negated: bool,
    items: Vec<ClassItem>,
}

#[derive(Clone, Copy, Debug)]
enum ClassItem {
    Range(char, char),
    Digit,
    Word,
}

type Caps = Vec<Option<(usize, usize)>>;

impl Class {
    fn has(&self, c: char) -> bool {
        let hit = self.items.iter().any(|i| match *i {
            ClassItem::Range(a, b) => (a..=b).contains(&c),
            ClassItem::Digit => c.is_ascii_digit(),
            ClassItem::Word => c.is_ascii_alphanumeric() || c == '_',
        });
        hit != self.negated
    }
}

impl Pattern {
    /// Compiles `source`. An error names the construct it refuses and lists what is read.
    pub(super) fn new(source: &str) -> Result<Pattern, String> {
        let chars: Vec<char> = source.chars().collect();
        let mut parser = Parser { chars: &chars, at: 0, groups: 0 };
        let nodes = parser.sequence(false).map_err(|e| format!("pattern '{source}': {e}"))?;
        if parser.groups != 2 {
            return Err(format!("pattern '{source}' has {} capture groups; it needs exactly two, the x and the y of a map", parser.groups));
        }
        Ok(Pattern { nodes })
    }

    /// The two groups' text when the whole of `name` matches.
    pub(super) fn captures<'a>(&self, name: &'a str) -> Option<[&'a str; 2]> {
        let offsets: Vec<usize> = name.char_indices().map(|(i, _)| i).chain([name.len()]).collect();
        let chars: Vec<char> = name.chars().collect();
        let mut caps: Caps = vec![None; 3];
        let end = chars.len();
        let whole = &mut |at: usize, _: &mut Caps| at == end;
        if !match_seq(&self.nodes, &chars, 0, &mut caps, whole) {
            return None;
        }
        let text = |g: usize| caps[g].map(|(a, b)| &name[offsets[a]..offsets[b]]);
        Some([text(1)?, text(2)?])
    }
}

struct Parser<'a> {
    chars: &'a [char],
    at: usize,
    groups: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn sequence(&mut self, in_group: bool) -> Result<Vec<Node>, String> {
        let mut nodes: Vec<Node> = Vec::new();
        loop {
            let Some(c) = self.peek() else {
                return if in_group { Err("a '(' is never closed".into()) } else { Ok(nodes) };
            };
            let start = self.at;
            self.at += 1;
            let atom = match c {
                '^' if !in_group && start == 0 => continue,
                '$' if !in_group && self.at == self.chars.len() => continue,
                ')' if in_group => return Ok(nodes),
                ')' => return Err("a ')' closes no group".into()),
                '(' => self.group()?,
                '[' => Atom::Class(self.class()?),
                '\\' => match self.escape()? {
                    ClassItem::Digit => Atom::Class(Class { negated: false, items: vec![ClassItem::Digit] }),
                    ClassItem::Word => Atom::Class(Class { negated: false, items: vec![ClassItem::Word] }),
                    ClassItem::Range(c, _) => Atom::Char(c),
                },
                '*' | '+' | '?' => return Err(format!("'{c}' has nothing before it to repeat")),
                '{' => {
                    self.at -= 1;
                    return Err(refused(&self.construct()));
                }
                '|' | '.' | '^' | '$' | '}' | ']' => return Err(refused(&c.to_string())),
                c => Atom::Char(c),
            };
            let (min, unbounded) = match self.peek() {
                Some('*') => (0, true),
                Some('+') => (1, true),
                Some('?') => (0, false),
                _ => {
                    nodes.push(Node { atom, min: 1, unbounded: false });
                    continue;
                }
            };
            let quantifier = self.chars[self.at];
            self.at += 1;
            if let Some(next @ ('*' | '+' | '?' | '{')) = self.peek() {
                let again = if next == '{' { self.construct() } else { next.to_string() };
                return Err(refused(&format!("{quantifier}{again}")));
            }
            if unbounded && let Atom::Group(_, inner) = &atom && holds_repeat(inner) {
                return Err(refused(&self.chars[start..self.at].iter().collect::<String>()));
            }
            nodes.push(Node { atom, min, unbounded });
        }
    }

    fn group(&mut self) -> Result<Atom, String> {
        if self.peek() == Some('?') {
            let mut text = String::from("(?");
            for &c in self.chars[self.at + 1..].iter().take(2).take_while(|c| "<=!:".contains(**c)) {
                text.push(c);
            }
            return Err(refused(&text));
        }
        self.groups += 1;
        let index = self.groups;
        Ok(Atom::Group(index, self.sequence(true)?))
    }

    fn construct(&mut self) -> String {
        let mut text = String::new();
        while let Some(c) = self.peek() {
            self.at += 1;
            text.push(c);
            if c == '}' {
                break;
            }
        }
        text
    }

    fn escape(&mut self) -> Result<ClassItem, String> {
        let Some(c) = self.peek() else {
            return Err("a '\\' ends the pattern".into());
        };
        self.at += 1;
        match c {
            'd' => Ok(ClassItem::Digit),
            'w' => Ok(ClassItem::Word),
            '.' | '-' | '\\' => Ok(ClassItem::Range(c, c)),
            c => Err(refused(&format!("\\{c}"))),
        }
    }

    fn class(&mut self) -> Result<Class, String> {
        let negated = self.peek() == Some('^');
        if negated {
            self.at += 1;
        }
        let mut items = Vec::new();
        loop {
            let Some(c) = self.peek() else {
                return Err("a '[' is never closed".into());
            };
            self.at += 1;
            let first = match c {
                ']' if !items.is_empty() => return Ok(Class { negated, items }),
                ']' => return Err("a class '[]' has no characters".into()),
                '[' => return Err(refused("[")),
                '\\' => self.escape()?,
                c => ClassItem::Range(c, c),
            };
            let ClassItem::Range(low, _) = first else {
                items.push(first);
                continue;
            };
            let is_range = self.peek() == Some('-') && self.chars.get(self.at + 1).is_some_and(|&n| n != ']');
            if !is_range {
                items.push(first);
                continue;
            }
            self.at += 1;
            let high = match self.peek() {
                Some('\\') => {
                    self.at += 1;
                    match self.escape()? {
                        ClassItem::Range(h, _) => h,
                        _ => return Err("a class range ends in a \\d or \\w".into()),
                    }
                }
                Some(h) => {
                    self.at += 1;
                    h
                }
                None => return Err("a '[' is never closed".into()),
            };
            if high < low {
                return Err(format!("the class range '{low}-{high}' runs backwards"));
            }
            items.push(ClassItem::Range(low, high));
        }
    }
}

fn holds_repeat(nodes: &[Node]) -> bool {
    nodes.iter().any(|n| n.min != 1 || n.unbounded || matches!(&n.atom, Atom::Group(_, inner) if holds_repeat(inner)))
}

fn refused(construct: &str) -> String {
    format!("'{construct}' is not read; this reads {READ}")
}

fn match_seq(nodes: &[Node], s: &[char], at: usize, caps: &mut Caps, k: &mut dyn FnMut(usize, &mut Caps) -> bool) -> bool {
    let Some((node, rest)) = nodes.split_first() else {
        return k(at, caps);
    };
    repeat(node, rest, s, at, 0, caps, k)
}

fn repeat(node: &Node, rest: &[Node], s: &[char], at: usize, count: usize, caps: &mut Caps, k: &mut dyn FnMut(usize, &mut Caps) -> bool) -> bool {
    if node.unbounded || count < 1 {
        let more = &mut |next: usize, caps: &mut Caps| (next != at || count < node.min) && repeat(node, rest, s, next, count + 1, caps, k);
        if match_atom(&node.atom, s, at, caps, more) {
            return true;
        }
    }
    count >= node.min && match_seq(rest, s, at, caps, k)
}

fn match_atom(atom: &Atom, s: &[char], at: usize, caps: &mut Caps, k: &mut dyn FnMut(usize, &mut Caps) -> bool) -> bool {
    match atom {
        Atom::Char(c) => s.get(at) == Some(c) && k(at + 1, caps),
        Atom::Class(class) => s.get(at).is_some_and(|&c| class.has(c)) && k(at + 1, caps),
        Atom::Group(index, inner) => {
            let index = *index;
            let close = &mut |end: usize, caps: &mut Caps| {
                let old = caps[index];
                caps[index] = Some((at, end));
                k(end, caps) || {
                    caps[index] = old;
                    false
                }
            };
            match_seq(inner, s, at, caps, close)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nums(p: &Pattern, name: &str) -> Option<(i32, i32)> {
        let [x, y] = p.captures(name)?;
        Some((x.parse().ok()?, y.parse().ok()?))
    }

    #[test]
    fn tileds_documented_example_reads_the_two_numbers_out_of_a_padded_name() {
        let p = Pattern::new(r"ow-p0*(\d+)-n0*(\d+)-o0000\.tmx").unwrap();
        assert_eq!(nums(&p, "ow-p003-n012-o0000.tmx"), Some((3, 12)));
        assert_eq!(nums(&p, "ow-p1-n1-o0000.tmx"), Some((1, 1)));
        assert_eq!(nums(&p, "ow-p000-n7-o0000.tmx"), Some((0, 7)), "0* gives back a 0 so \\d+ has a digit");
        assert_eq!(nums(&p, "ow-p003-n012-o0000.tmx.bak"), None, "the whole name must match");
        assert_eq!(nums(&p, "x-ow-p003-n012-o0000.tmx"), None);
        assert_eq!(nums(&p, "ow-p003-n012-o0001.tmx"), None);
        assert_eq!(nums(&p, "ow-p003-n012-o0000xtmx"), None, "an escaped dot is a dot");
    }

    #[test]
    fn a_minus_sign_in_a_group_reads_negative_numbers() {
        let p = Pattern::new(r"map_(-?\d+)_(-?\d+)\.tmj").unwrap();
        assert_eq!(nums(&p, "map_-1_0.tmj"), Some((-1, 0)));
        assert_eq!(nums(&p, "map_2_-30.tmj"), Some((2, -30)));
        assert_eq!(nums(&p, "map_--1_0.tmj"), None);
        assert_eq!(nums(&p, "map__0.tmj"), None);
    }

    #[test]
    fn classes_groups_and_repeats_match_what_they_say() {
        let p = Pattern::new(r"([a-c]+)(\w?)x").unwrap();
        assert_eq!(p.captures("abcx"), Some(["abc", ""]));
        assert_eq!(p.captures("abcdx"), Some(["abc", "d"]));
        assert_eq!(p.captures("abcddx"), None);
        let p = Pattern::new(r"([^_\d]+)_(\d+)").unwrap();
        assert_eq!(p.captures("ab_12"), Some(["ab", "12"]));
        assert_eq!(p.captures("a1_12"), None);
        let p = Pattern::new(r"((?:)").unwrap_err();
        assert!(p.contains("(?:"), "{p}");
        let p = Pattern::new(r"([\w\-]+)\\(\d+)").unwrap();
        assert_eq!(p.captures(r"a-b_c\9"), Some(["a-b_c", "9"]));
        let p = Pattern::new(r"((a|)b)").unwrap_err();
        assert!(p.contains("'|'"), "{p}");
    }

    #[test]
    fn a_group_that_repeats_or_nests_still_counts_and_matches() {
        let p = Pattern::new(r"(\d)+_(\d)").unwrap();
        assert_eq!(p.captures("123_4"), Some(["3", "4"]), "a repeated group keeps its last pass");
        assert_eq!(Pattern::new(r"((\d))_(\d)").unwrap_err(), "pattern '((\\d))_(\\d)' has 3 capture groups; it needs exactly two, the x and the y of a map");
        let p = Pattern::new(r"()*_(\d)").unwrap();
        assert_eq!(p.captures("_4"), None, "an empty repeat ends, and a group that never matched is no number");
    }

    #[test]
    fn a_construct_that_is_not_read_is_refused_by_name() {
        let refused = |p: &str| Pattern::new(p).unwrap_err();
        for (pattern, named) in [
            (r"a{2}(\d)(\d)", "'{2}'"),
            (r"(\d)+{2}(\d)", "'+{2}'"),
            (r"a{2,3}(\d)(\d)", "'{2,3}'"),
            (r"(\d)(\d)(?=x)", "'(?='"),
            (r"(\d)(\d)(?!x)", "'(?!'"),
            (r"(?<=a)(\d)(\d)", "'(?<='"),
            (r"(?:a)(\d)(\d)", "'(?:'"),
            (r"(\d)(\d)a|b", "'|'"),
            (r"(\d)(\d).", "'.'"),
            (r"(\d)^(\d)", "'^'"),
            (r"(^\d)(\d)", "'^'"),
            (r"(\d)$(\d)", "'$'"),
            (r"(\d)(\d$)", "'$'"),
            (r"(\w+)+_(\d+)\.tmj", r"'(\w+)+'"),
            (r"(a?)*(\d)_(\d)", "'(a?)*'"),
            (r"(\d)_((\d+)x)*", r"'((\d+)x)*'"),
            (r"(\d+?)(\d)", "'+?'"),
            (r"(\d)(\d)\s", "'\\s'"),
            (r"(\d)(\d)[[:alpha:]]", "'['"),
        ] {
            let e = refused(pattern);
            assert!(e.contains(named) && e.contains("is not read; this reads literal characters"), "{pattern}: {e}");
        }
        assert!(refused(r"(\d)(\d").contains("never closed"));
        assert!(refused(r"(\d)(\d))").contains("closes no group"));
        assert!(refused(r"*(\d)(\d)").contains("nothing before it"));
        assert!(refused(r"[z-a](\d)(\d)").contains("runs backwards"));
        assert!(refused(r"[](\d)(\d)").contains("no characters"));
        assert!(refused(r"(\d)(\d)\").contains("ends the pattern"));
    }

    #[test]
    fn a_leading_caret_and_a_trailing_dollar_change_nothing_as_the_whole_name_must_match() {
        let p = Pattern::new(r"^map_(\d+)_(\d+)\.tmj$").unwrap();
        assert_eq!(nums(&p, "map_1_2.tmj"), Some((1, 2)));
        assert_eq!(nums(&p, "xmap_1_2.tmj"), None);
        assert_eq!(nums(&p, "map_1_2.tmj.bak"), None);
        let p = Pattern::new(r"(\d)_(\d)\\$").unwrap();
        assert_eq!(p.captures(r"1_2\"), Some(["1", "2"]));
    }

    #[test]
    fn a_repeated_group_that_holds_no_repeat_still_repeats() {
        let p = Pattern::new(r"(ab)+_(\d?)").unwrap();
        assert_eq!(p.captures("abab_"), Some(["ab", ""]));
        assert!(Pattern::new(r"(\d+)?_(\d)").is_ok());
    }

    #[test]
    fn a_pattern_needs_exactly_two_groups() {
        assert!(Pattern::new(r"map_(\d+)\.tmj").unwrap_err().contains("has 1 capture groups; it needs exactly two"));
        assert!(Pattern::new(r"map\.tmj").unwrap_err().contains("has 0 capture groups"));
    }
}
