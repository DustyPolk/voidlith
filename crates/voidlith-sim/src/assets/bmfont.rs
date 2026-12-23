//! BMFont files (SPEC 8.9): what a `.fnt` file says, in any of the three forms AngelCode's
//! tool writes (text, XML and binary), before any page image is read. Touches no GPU.
//!
//! The text form is one element per line, `tag key=value ...`. The XML form has the same
//! elements and keys, as `<tag key="value" />`. The binary form (version 3) is blocks:
//! 2 is `common`, 3 the page names, 4 the characters and 5 the kerning pairs. All three
//! produce the same `BmFont`.

use std::borrow::Cow;

/// What a colour channel of a page holds, from `common`'s `alphaChnl`, `redChnl`,
/// `greenChnl` and `blueChnl`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum ChannelUse {
    /// The glyph's picture.
    #[default]
    Glyph,
    Outline,
    GlyphAndOutline,
    Zero,
    One,
}

impl ChannelUse {
    fn from_code(code: i64) -> ChannelUse {
        match code {
            1 => ChannelUse::Outline,
            2 => ChannelUse::GlyphAndOutline,
            3 => ChannelUse::Zero,
            4 => ChannelUse::One,
            _ => ChannelUse::Glyph,
        }
    }
}

/// How a page's four channels are used. A packed font keeps a different glyph in each
/// channel, which a `char`'s `chnl` names.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Channels {
    pub packed: bool,
    pub alpha: ChannelUse,
    pub red: ChannelUse,
    pub green: ChannelUse,
    pub blue: ChannelUse,
}

impl Default for Channels {
    /// What a file that says nothing means: a glyph in alpha, colour channels set to one.
    fn default() -> Channels {
        Channels { packed: false, alpha: ChannelUse::Glyph, red: ChannelUse::One, green: ChannelUse::One, blue: ChannelUse::One }
    }
}

/// A BMFont file: what it says, before any image is read.
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq)]
pub struct BmFont {
    pub line_height: u32,
    /// Page image file names, by page id, as the file gives them (relative to the file).
    pub pages: Vec<String>,
    pub chars: Vec<BmChar>,
    pub kerning: Vec<(char, char, i32)>,
    pub channels: Channels,
}

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq)]
pub struct BmChar {
    pub ch: char,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub offset: (i32, i32),
    pub advance: u32,
    pub page: usize,
    /// The channels the glyph is in: 15 for all four, 1, 2, 4 and 8 for blue, green, red
    /// and alpha alone.
    pub chnl: u8,
}

/// Reads a BMFont file in any form. The start picks the form: `BMF` is binary, `<?xml` or
/// `<font` is XML, anything else is text. Unknown lines, elements and keys are ignored.
#[doc(hidden)]
pub fn parse_bmfont(bytes: &[u8]) -> Result<BmFont, String> {
    let mut font = BmFont { line_height: 0, pages: Vec::new(), chars: Vec::new(), kerning: Vec::new(), channels: Channels::default() };
    if bytes.starts_with(b"BMF") {
        read_binary(bytes, &mut font)?;
    } else {
        let text = std::str::from_utf8(bytes).map_err(|e| format!("byte {}: the file is not UTF-8 text", e.valid_up_to()))?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        if text.trim_start().starts_with("<?xml") || text.trim_start().starts_with("<font") {
            read_xml(text, &mut font)?;
        } else {
            let mut pairs = Vec::new();
            for (n, line) in text.lines().enumerate() {
                let mut words = Tokens(line.trim());
                let Some(tag) = words.next() else { continue };
                pairs.clear();
                pairs.extend(words.filter_map(|w| w.split_once('=')).map(|(k, v)| (k, Cow::Borrowed(v.trim_matches('"')))));
                apply(&mut font, tag, &pairs, n + 1)?;
            }
        }
    }
    finish(font)
}

fn finish(font: BmFont) -> Result<BmFont, String> {
    if font.line_height == 0 {
        return Err("no `common` line with a lineHeight".into());
    }
    if font.pages.is_empty() || font.pages.iter().any(String::is_empty) {
        return Err("a page is missing: every page id from 0 needs a `page` line".into());
    }
    if let Some(c) = font.chars.iter().find(|c| c.page >= font.pages.len()) {
        return Err(format!("character {:?} is on page {}, which the file does not name", c.ch, c.page));
    }
    Ok(font)
}

fn apply(font: &mut BmFont, tag: &str, pairs: &[(&str, Cow<str>)], line: usize) -> Result<(), String> {
    let get = |key: &str| pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_ref());
    let num = |key: &str| -> Result<i64, String> {
        let v = get(key).ok_or_else(|| format!("line {line}: `{tag}` has no `{key}`"))?;
        v.trim().parse::<i64>().map_err(|_| format!("line {line}: `{key}={v}` is not a whole number"))
    };
    let opt = |key: &str, default: i64| if get(key).is_some() { num(key) } else { Ok(default) };
    match tag {
        "common" => {
            font.line_height = num("lineHeight")?.max(1) as u32;
            font.channels = Channels {
                packed: opt("packed", 0)? != 0,
                alpha: ChannelUse::from_code(opt("alphaChnl", 0)?),
                red: ChannelUse::from_code(opt("redChnl", 4)?),
                green: ChannelUse::from_code(opt("greenChnl", 4)?),
                blue: ChannelUse::from_code(opt("blueChnl", 4)?),
            };
        }
        "page" => {
            let id = num("id")?.max(0) as usize;
            let file = get("file").ok_or_else(|| format!("line {line}: a page with no file"))?;
            add_page(font, id, file.to_string());
        }
        "char" => {
            let id = num("id")?;
            let Some(ch) = u32::try_from(id).ok().and_then(char::from_u32) else { return Ok(()) };
            font.chars.push(BmChar {
                ch,
                x: num("x")?.max(0) as u32,
                y: num("y")?.max(0) as u32,
                w: num("width")?.max(0) as u32,
                h: num("height")?.max(0) as u32,
                offset: (opt("xoffset", 0)? as i32, opt("yoffset", 0)? as i32),
                advance: num("xadvance")?.max(0) as u32,
                page: opt("page", 0)?.max(0) as usize,
                chnl: opt("chnl", 15)?.clamp(0, 255) as u8,
            });
        }
        "kerning" => {
            let (a, b) = (num("first")?, num("second")?);
            let as_char = |v: i64| u32::try_from(v).ok().and_then(char::from_u32);
            if let (Some(a), Some(b)) = (as_char(a), as_char(b)) {
                font.kerning.push((a, b, num("amount")? as i32));
            }
        }
        _ => {}
    }
    Ok(())
}

fn add_page(font: &mut BmFont, id: usize, file: String) {
    if font.pages.len() <= id {
        font.pages.resize(id + 1, String::new());
    }
    font.pages[id] = file;
}

struct Tokens<'a>(&'a str);

impl<'a> Iterator for Tokens<'a> {
    type Item = &'a str;
    fn next(&mut self) -> Option<&'a str> {
        let s = self.0.trim_start();
        if s.is_empty() {
            return None;
        }
        let mut quoted = false;
        let end = s.char_indices().find(|&(_, c)| {
            if c == '"' {
                quoted = !quoted;
            }
            c.is_whitespace() && !quoted
        });
        let end = end.map_or(s.len(), |(i, _)| i);
        self.0 = &s[end..];
        Some(&s[..end])
    }
}

/// Needs no XML library: the files are flat.
fn read_xml(text: &str, font: &mut BmFont) -> Result<(), String> {
    let mut rest = text;
    let (mut line, mut counted) = (1, 0);
    while let Some(open) = rest.find('<') {
        let from = text.len() - rest.len() + open;
        line += text[counted..from].matches('\n').count();
        counted = from;
        rest = &rest[open + 1..];
        if let Some(after) = rest.strip_prefix("!--") {
            let end = after.find("-->").ok_or_else(|| format!("line {line}: a comment is never closed"))?;
            rest = &after[end + 3..];
            continue;
        }
        let end = element_end(rest).ok_or_else(|| format!("line {line}: an element is never closed"))?;
        let body = &rest[..end];
        rest = &rest[end + 1..];
        if body.starts_with(['?', '/', '!']) {
            continue;
        }
        let body = body.strip_suffix('/').unwrap_or(body);
        let name_end = body.find(|c: char| c.is_whitespace()).unwrap_or(body.len());
        let pairs = attributes(&body[name_end..]).map_err(|e| format!("line {line}: {e}"))?;
        apply(font, &body[..name_end], &pairs, line)?;
    }
    Ok(())
}

fn element_end(s: &str) -> Option<usize> {
    let mut quote = None;
    for (i, &b) in s.as_bytes().iter().enumerate() {
        match (quote, b) {
            (None, b'"' | b'\'') => quote = Some(b),
            (Some(q), b) if b == q => quote = None,
            (None, b'>') => return Some(i),
            _ => {}
        }
    }
    None
}

fn attributes(mut s: &str) -> Result<Vec<(&str, Cow<'_, str>)>, String> {
    let mut out = Vec::new();
    loop {
        s = s.trim_start();
        if s.is_empty() {
            return Ok(out);
        }
        let eq = s.find('=').ok_or_else(|| format!("`{s}` is not key=\"value\""))?;
        let key = s[..eq].trim();
        s = s[eq + 1..].trim_start();
        let quote = s.chars().next().filter(|c| matches!(c, '"' | '\'')).ok_or_else(|| format!("`{key}` has no quoted value"))?;
        let close = s[1..].find(quote).ok_or_else(|| format!("the value of `{key}` is never closed"))?;
        out.push((key, decode_entities(&s[1..1 + close])));
        s = &s[close + 2..];
    }
}

fn decode_entities(s: &str) -> Cow<'_, str> {
    if !s.contains('&') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let decoded = rest.find(';').and_then(|semi| {
            let c = match &rest[1..semi] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                n => {
                    let digits = n.strip_prefix('#')?;
                    let code = match digits.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => digits.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, semi + 1))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

fn read_binary(bytes: &[u8], font: &mut BmFont) -> Result<(), String> {
    match bytes.get(3) {
        Some(3) => {}
        Some(v) => return Err(format!("byte 3: the binary font is version {v}, and only version 3 is read")),
        None => return Err("byte 3: the binary font ends in its header".into()),
    }
    let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let i16_at = |b: &[u8], i: usize| i16::from_le_bytes([b[i], b[i + 1]]);
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let mut at = 4;
    while at < bytes.len() {
        let kind = bytes[at];
        let Some(size) = bytes.get(at + 1..at + 5).map(|s| u32_at(s, 0) as usize) else {
            return Err(format!("byte {at}: block {kind} ends before its size"));
        };
        let start = at + 5;
        let Some(data) = bytes.get(start..).and_then(|rest| rest.get(..size)) else {
            return Err(format!("byte {at}: block {kind} is {size} bytes but the file has {} after its start", bytes.len() - start));
        };
        match kind {
            1 => {}
            2 => {
                if size < 15 {
                    return Err(format!("byte {at}: the common block is {size} bytes, not 15"));
                }
                font.line_height = u32::from(u16_at(data, 0)).max(1);
                font.channels = Channels {
                    packed: data[10] & 0x80 != 0,
                    alpha: ChannelUse::from_code(data[11].into()),
                    red: ChannelUse::from_code(data[12].into()),
                    green: ChannelUse::from_code(data[13].into()),
                    blue: ChannelUse::from_code(data[14].into()),
                };
            }
            3 => {
                let names = data.strip_suffix(&[0]).unwrap_or(data);
                for (id, name) in names.split(|&b| b == 0).enumerate() {
                    let name = std::str::from_utf8(name).map_err(|_| format!("byte {}: page {id}'s name is not UTF-8", start))?;
                    add_page(font, id, name.to_string());
                }
            }
            4 => {
                if size % 20 != 0 {
                    return Err(format!("byte {at}: the chars block is {size} bytes, which is not a whole number of 20-byte characters"));
                }
                for c in data.chunks_exact(20) {
                    let Some(ch) = char::from_u32(u32_at(c, 0)) else { continue };
                    font.chars.push(BmChar {
                        ch,
                        x: u16_at(c, 4).into(),
                        y: u16_at(c, 6).into(),
                        w: u16_at(c, 8).into(),
                        h: u16_at(c, 10).into(),
                        offset: (i16_at(c, 12).into(), i16_at(c, 14).into()),
                        advance: i16_at(c, 16).max(0) as u32,
                        page: c[18].into(),
                        chnl: c[19],
                    });
                }
            }
            5 => {
                if size % 10 != 0 {
                    return Err(format!("byte {at}: the kerning block is {size} bytes, which is not a whole number of 10-byte pairs"));
                }
                for k in data.chunks_exact(10) {
                    if let (Some(a), Some(b)) = (char::from_u32(u32_at(k, 0)), char::from_u32(u32_at(k, 4))) {
                        font.kerning.push((a, b, i16_at(k, 8).into()));
                    }
                }
            }
            _ => return Err(format!("byte {at}: block type {kind} is not one of 1 to 5")),
        }
        at = start + size;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "\
info face=\"t\" size=4
common lineHeight=6 base=4 scaleW=8 scaleH=4 pages=1 packed=1 alphaChnl=0 redChnl=2 greenChnl=3 blueChnl=1
page id=0 file=\"a b.png\"
chars count=2
char id=65 x=1 y=2 width=3 height=4 xoffset=-1 yoffset=2 xadvance=5 page=0 chnl=4
char id=66 x=0 y=0 width=2 height=2 xoffset=0 yoffset=0 xadvance=3 page=0 chnl=15
kernings count=1
kerning first=65 second=66 amount=-2
";

    const XML: &str = "<?xml version=\"1.0\"?>
<font>
  <info face=\"t\" size=\"4\"/>
  <common lineHeight=\"6\" base=\"4\" scaleW=\"8\" scaleH=\"4\" pages=\"1\" packed=\"1\" alphaChnl=\"0\" redChnl=\"2\" greenChnl=\"3\" blueChnl=\"1\"/>
  <pages><page id=\"0\" file=\"a b.png\" /></pages>
  <chars count=\"2\">
    <!-- a comment with <char id=\"1\"> in it -->
    <char id=\"65\" x=\"1\" y=\"2\" width=\"3\" height=\"4\" xoffset=\"-1\" yoffset=\"2\" xadvance=\"5\" page=\"0\" chnl=\"4\" />
    <char id=\"66\" x=\"0\" y=\"0\" width=\"2\" height=\"2\" xoffset=\"0\" yoffset=\"0\" xadvance=\"3\" page=\"0\" chnl=\"15\" />
  </chars>
  <kernings count=\"1\"><kerning first=\"65\" second=\"66\" amount=\"-2\" /></kernings>
</font>
";

    fn block(kind: u8, data: &[u8]) -> Vec<u8> {
        let mut out = vec![kind];
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        out
    }

    fn binary_char(id: u32, x: u16, y: u16, w: u16, h: u16, xo: i16, yo: i16, adv: i16, page: u8, chnl: u8) -> Vec<u8> {
        let mut c = id.to_le_bytes().to_vec();
        for v in [x, y, w, h] {
            c.extend(v.to_le_bytes());
        }
        for v in [xo, yo, adv] {
            c.extend(v.to_le_bytes());
        }
        c.extend([page, chnl]);
        c
    }

    fn binary(chars: &[Vec<u8>], kerning: &[(u32, u32, i16)], pages: &[&str]) -> Vec<u8> {
        let mut common = Vec::new();
        for v in [6u16, 4, 8, 4, pages.len() as u16] {
            common.extend(v.to_le_bytes());
        }
        common.extend([0x80, 0, 2, 3, 1]);
        let mut names = Vec::new();
        for p in pages {
            names.extend(p.bytes());
            names.push(0);
        }
        let mut out = b"BMF\x03".to_vec();
        out.extend(block(1, &[0; 15]));
        out.extend(block(2, &common));
        out.extend(block(3, &names));
        out.extend(block(4, &chars.concat()));
        let mut pairs = Vec::new();
        for &(a, b, k) in kerning {
            pairs.extend(a.to_le_bytes());
            pairs.extend(b.to_le_bytes());
            pairs.extend(k.to_le_bytes());
        }
        out.extend(block(5, &pairs));
        out
    }

    fn sample_binary() -> Vec<u8> {
        binary(&[binary_char(65, 1, 2, 3, 4, -1, 2, 5, 0, 4), binary_char(66, 0, 0, 2, 2, 0, 0, 3, 0, 15)], &[(65, 66, -2)], &["a b.png"])
    }

    #[test]
    fn the_three_forms_read_the_same_font() {
        let text = parse_bmfont(TEXT.as_bytes()).unwrap();
        assert_eq!(text.line_height, 6);
        assert_eq!(text.pages, ["a b.png"]);
        assert_eq!(text.chars.len(), 2);
        assert_eq!((text.chars[0].x, text.chars[0].y, text.chars[0].w, text.chars[0].h), (1, 2, 3, 4));
        assert_eq!((text.chars[0].offset, text.chars[0].advance, text.chars[0].chnl), ((-1, 2), 5, 4));
        assert_eq!(text.chars[1].chnl, 15);
        assert_eq!(text.kerning, [('A', 'B', -2)]);
        let channels = Channels { packed: true, alpha: ChannelUse::Glyph, red: ChannelUse::GlyphAndOutline, green: ChannelUse::Zero, blue: ChannelUse::Outline };
        assert_eq!(text.channels, channels);
        assert_eq!(parse_bmfont(XML.as_bytes()).unwrap(), text);
        assert_eq!(parse_bmfont(&sample_binary()).unwrap(), text);
    }

    #[test]
    fn a_file_that_says_nothing_of_channels_has_a_glyph_in_alpha_and_chnl_15() {
        let font = parse_bmfont(b"common lineHeight=8\npage id=0 file=x.png\nchar id=65 x=0 y=0 width=1 height=1 xadvance=2").unwrap();
        assert_eq!(font.channels, Channels::default());
        assert_eq!(font.chars[0].chnl, 15);
    }

    #[test]
    fn xml_values_decode_the_five_entities() {
        let xml = "<font><common lineHeight=\"8\"/><page id=\"0\" file=\"a&amp;b &lt;&gt; &quot;c&quot; &apos;d&apos;.png\"/></font>";
        assert_eq!(parse_bmfont(xml.as_bytes()).unwrap().pages, ["a&b <> \"c\" 'd'.png"]);
        let single = "<font><common lineHeight='8'/><page id='0' file='x\"y.png'/></font>";
        assert_eq!(parse_bmfont(single.as_bytes()).unwrap().pages, ["x\"y.png"]);
        assert_eq!(decode_entities("&amp;lt; &#65;&#x42; &bogus; & end"), "&lt; AB &bogus; & end");
    }

    #[test]
    fn xml_may_start_with_a_byte_order_mark() {
        let xml = "\u{feff}<font><common lineHeight=\"8\"/><page id=\"0\" file=\"p.png\"/></font>";
        assert_eq!(parse_bmfont(xml.as_bytes()).unwrap().line_height, 8);
    }

    #[test]
    fn a_broken_xml_names_its_line() {
        let err = parse_bmfont(b"<font>\n<common lineHeight=\"8\"/>\n<page id=\"0\" file=\"p.png/>\n</font>").unwrap_err();
        assert!(err.contains("line 3"), "{err}");
        let err = parse_bmfont(b"<font>\n<common lineHeight=eight/>").unwrap_err();
        assert!(err.contains("line 2"), "{err}");
        let err = parse_bmfont(b"<font><common lineHeight=\"x\"/>").unwrap_err();
        assert!(err.contains("whole number"), "{err}");
    }

    #[test]
    fn a_binary_block_cut_off_names_where_it_starts() {
        let whole = sample_binary();
        let chars_at = 4 + 5 + 15 + 5 + 15 + 5 + 8;
        assert_eq!(whole[chars_at], 4);
        for cut in [chars_at + 5 + 7, chars_at + 3, chars_at + 5 + 40 - 1] {
            let err = parse_bmfont(&whole[..cut]).unwrap_err();
            assert!(err.starts_with(&format!("byte {chars_at}:")), "cut at {cut}: {err}");
        }
        let err = parse_bmfont(&whole[..whole.len() - 1]).unwrap_err();
        assert!(err.starts_with(&format!("byte {}:", whole.len() - 5 - 10)), "{err}");
    }

    #[test]
    fn a_binary_font_with_a_bad_version_or_block_is_refused() {
        let mut bad = sample_binary();
        bad[3] = 2;
        let err = parse_bmfont(&bad).unwrap_err();
        assert!(err.starts_with("byte 3:") && err.contains("version 2"), "{err}");
        assert!(parse_bmfont(b"BMF").unwrap_err().starts_with("byte 3:"));
        let mut odd = b"BMF\x03".to_vec();
        odd.extend(block(9, &[0]));
        assert!(parse_bmfont(&odd).unwrap_err().starts_with("byte 4:"));
        let mut uneven = binary(&[], &[], &["p.png"]);
        let at = uneven.len() - 5;
        uneven.truncate(at);
        uneven.extend(block(4, &[0; 21]));
        let err = parse_bmfont(&uneven).unwrap_err();
        assert!(err.contains("20-byte"), "{err}");
    }

    #[test]
    fn a_char_on_a_page_the_file_lacks_is_an_error_in_every_form() {
        let text = TEXT.replace("page=0 chnl=15", "page=1 chnl=15");
        let xml = XML.replace("page=\"0\" chnl=\"15\"", "page=\"1\" chnl=\"15\"");
        let bin = binary(&[binary_char(66, 0, 0, 2, 2, 0, 0, 3, 1, 15)], &[], &["p.png"]);
        for bytes in [text.as_bytes(), xml.as_bytes(), &bin] {
            let err = parse_bmfont(bytes).unwrap_err();
            assert!(err.contains("page 1"), "{err}");
        }
    }

    #[test]
    fn a_binary_font_keeps_characters_past_latin_1_and_their_kerning() {
        let bin = binary(&[binary_char(0x540d, 0, 0, 2, 2, 0, 0, 3, 0, 15), binary_char(0x1f600, 2, 0, 2, 2, 0, 0, 3, 0, 15), binary_char(0xd800, 0, 0, 1, 1, 0, 0, 1, 0, 15)], &[(0x540d, 0x1f600, -3)], &["p.png"]);
        let font = parse_bmfont(&bin).unwrap();
        assert_eq!(font.chars.iter().map(|c| c.ch).collect::<String>(), "\u{540d}\u{1f600}", "a surrogate is not a character and is skipped");
        assert_eq!(font.kerning, [('\u{540d}', '\u{1f600}', -3)]);
    }

    #[test]
    fn a_page_with_no_name_in_the_binary_form_is_an_error() {
        let bin = binary(&[], &[], &[]);
        assert!(parse_bmfont(&bin).unwrap_err().contains("page"));
    }

    #[test]
    fn text_that_is_not_utf_8_names_the_byte() {
        let err = parse_bmfont(b"common lineHeight=8\n\xff\xfe").unwrap_err();
        assert!(err.starts_with("byte 20:"), "{err}");
    }
}
