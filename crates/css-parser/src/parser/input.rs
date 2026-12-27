//! Port of `src/parser/input.ts`.
//!
//! css input: utf-8 bytes (the preferred input: the bindings pass the bytes of an `ArrayBuffer`) or a string. ascii
//! and utf-8 input is read from its bytes without copy: the same shared buffer is the text and the code units. the
//! offsets of the tokens of a utf-8 css are byte offsets, see [`Utf8Text`].

use crate::parser::utils::codes::CodeUnits;
use std::rc::Rc;

/// css input
#[derive(Clone, Debug)]
pub enum CssInput {
    /// a string
    Str(Rc<str>),
    /// utf-8 bytes
    Bytes(Rc<[u8]>),
}

impl From<&str> for CssInput {
    fn from(s: &str) -> Self {
        CssInput::Str(Rc::from(s))
    }
}

impl From<String> for CssInput {
    fn from(s: String) -> Self {
        CssInput::Str(Rc::from(s))
    }
}

impl From<Vec<u8>> for CssInput {
    fn from(b: Vec<u8>) -> Self {
        CssInput::Bytes(Rc::from(b))
    }
}

/// the css read by the tokenizer: the code units and the text
#[derive(Clone, Debug)]
pub struct CssCodeUnits {
    /// the code units of the css: the bytes of an ascii or utf-8 css (see [`Self::utf8`]), without copy. the utf-16
    /// code units otherwise
    pub codes: CodeUnits,
    /// the text of the css
    pub text: Rc<str>,
    /// utf-8 css that is not ascii: the positions of the non ascii characters. the offsets of the tokens are byte
    /// offsets
    pub utf8: Option<Rc<Utf8Text>>,
}

/// the utf-8 css is read as utf-16 code units when more than 1 byte in 16 is not ascii, see [`scan_utf8`]
const DENSE_SHIFT: u32 = 4;

/// the positions of the non ascii characters of a utf-8 css that is not ascii. the tokenizer reads the bytes, the offsets
/// of the tokens are byte offsets. the values of the tokens that are interned as ranges of the source are ascii (see
/// [`crate::parser::tokenize::Tokenizer::intern_value`]). the locations of the nodes, the columns of the source maps and
/// the length of the css are utf-16 offsets, see [`Utf8Text::utf16`]
#[derive(Debug, Default)]
pub struct Utf8Text {
    /// the offsets of the non ascii characters, in increasing order
    positions: Box<[u32]>,
    /// the number of bytes minus the number of utf-16 code units of the non ascii characters, up to the character at the
    /// same index in the positions (included)
    deltas: Box<[u32]>,
}

impl Utf8Text {
    /// the positions of the non ascii characters of valid utf-8 bytes (see `StringTable::import()`). None when the bytes
    /// are ascii
    pub fn from_bytes(bytes: &[u8]) -> Option<Rc<Self>> {
        if bytes.is_ascii() {
            return None;
        }
        scan_utf8(bytes, usize::MAX).map(Rc::new)
    }

    /// index of the first non ascii character at or after an offset
    #[inline]
    fn search(&self, offset: usize) -> usize {
        self.positions.partition_point(|&p| (p as usize) < offset)
    }

    /// true if a range of the bytes has non ascii characters
    #[inline]
    pub fn has_non_ascii(&self, start: usize, end: usize) -> bool {
        let index = self.search(start);
        index < self.positions.len() && (self.positions[index] as usize) < end
    }

    /// the utf-16 offset of a byte offset (the offset of a character)
    #[inline]
    pub fn utf16(&self, offset: usize) -> usize {
        let index = self.search(offset);
        if index == 0 {
            offset
        } else {
            offset - self.deltas[index - 1] as usize
        }
    }
}

/// read the bytes of a utf-8 css that is not ascii: the positions of the non ascii characters are recorded. None when
/// the bytes are read as utf-16 code units:
///
/// - they are not valid utf-8 (the invalid sequences are replaced by U+FFFD when they are decoded)
/// - they contain characters that are new lines (U+2028, U+2029) or that are lowercased to an ascii letter (KELVIN SIGN,
///   U+212A)
/// - more than `limit` characters are not ascii
fn scan_utf8(bytes: &[u8], limit: usize) -> Option<Utf8Text> {
    if std::str::from_utf8(bytes).is_err() {
        return None;
    }
    let mut positions: Vec<u32> = Vec::new();
    let mut deltas: Vec<u32> = Vec::new();
    let mut delta: u32 = 0;
    let mut i = 0;
    let length = bytes.len();
    while i < length {
        // the ascii bytes are skipped 8 at a time
        while i + 8 <= length {
            let word = u64::from_le_bytes(bytes[i..i + 8].try_into().expect("8 bytes"));
            if word & 0x8080_8080_8080_8080 != 0 {
                break;
            }
            i += 8;
        }
        if i >= length {
            break;
        }
        let code = bytes[i];
        if code < 0x80 {
            i += 1;
            continue;
        }
        // valid utf-8: the length of the character is given by its first byte
        let size = if code >= 0xf0 {
            4
        } else if code >= 0xe0 {
            3
        } else {
            2
        };
        // U+2028, U+2029, U+212A
        if code == 0xe2 {
            let (next, last) = (bytes[i + 1], bytes[i + 2]);
            if (next == 0x80 && (last == 0xa8 || last == 0xa9)) || (next == 0x84 && last == 0xaa) {
                return None;
            }
        }
        if positions.len() >= limit {
            return None;
        }
        // a 4 bytes character is a surrogate pair: 2 code units
        delta += if size == 4 { 2 } else { size - 1 };
        positions.push(i as u32);
        deltas.push(delta);
        i += size as usize;
    }
    Some(Utf8Text { positions: positions.into(), deltas: deltas.into() })
}

/// view shared ascii / utf-8 bytes as a string without copy
pub fn rc_bytes_to_str(bytes: Rc<[u8]>) -> Result<Rc<str>, Rc<[u8]>> {
    if std::str::from_utf8(&bytes).is_err() {
        return Err(bytes);
    }
    // SAFETY: `str` and `[u8]` have the same layout and the bytes are valid utf-8
    Ok(unsafe { Rc::from_raw(Rc::into_raw(bytes) as *const str) })
}

/// view a shared string as bytes without copy
pub fn rc_str_to_bytes(text: Rc<str>) -> Rc<[u8]> {
    // SAFETY: `str` and `[u8]` have the same layout
    unsafe { Rc::from_raw(Rc::into_raw(text) as *const [u8]) }
}

/// true if the input is empty
pub fn is_empty_input(input: &CssInput) -> bool {
    match input {
        CssInput::Str(s) => s.is_empty(),
        CssInput::Bytes(b) => b.is_empty(),
    }
}

/// the utf-16 code units of a text. the ascii characters are copied as they are, the other characters are encoded: the
/// buffer is allocated once, `encode_utf16().collect()` grows it many times
fn utf16_units(text: &str) -> Rc<[u16]> {
    let bytes = text.as_bytes();
    let mut units: Vec<u16> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte < 0x80 {
            units.push(byte as u16);
            i += 1;
            continue;
        }
        // a character starts at i: the bytes are valid utf-8
        let c = text[i..].chars().next().expect("utf-8 character");
        let mut buffer = [0u16; 2];
        units.extend_from_slice(c.encode_utf16(&mut buffer));
        i += c.len_utf8();
    }
    units.into()
}

/// convert the css input to code units:
///
/// - an ascii input is read from its bytes: the code units are the bytes
/// - a utf-8 input is read from its bytes (see [`Utf8Text`]): the offsets of the tokens are byte offsets
/// - the inputs that are not valid utf-8, that contain U+2028, U+2029 or U+212A, or that are mostly not ascii, are
///   decoded (utf-8, without byte order mark) to utf-16 code units: the positions of the tokens are utf-16 positions,
///   like the positions in a javascript string
pub fn to_code_units(input: Option<&CssInput>) -> CssCodeUnits {
    let empty = || CssCodeUnits { codes: CodeUnits::Bytes(Rc::from(&[][..])), text: Rc::from(""), utf8: None };
    match input {
        None => empty(),
        Some(CssInput::Str(text)) => {
            if text.is_empty() {
                return empty();
            }
            if text.is_ascii() {
                return CssCodeUnits { codes: CodeUnits::Bytes(rc_str_to_bytes(text.clone())), text: text.clone(), utf8: None };
            }
            match scan_utf8(text.as_bytes(), text.len() >> DENSE_SHIFT) {
                Some(utf8) => {
                    CssCodeUnits { codes: CodeUnits::Bytes(rc_str_to_bytes(text.clone())), text: text.clone(), utf8: Some(Rc::new(utf8)) }
                }
                None => CssCodeUnits { codes: CodeUnits::Utf16(utf16_units(text)), text: text.clone(), utf8: None },
            }
        }
        Some(CssInput::Bytes(bytes)) => {
            if bytes.is_empty() {
                return empty();
            }
            if bytes.is_ascii() {
                let text = rc_bytes_to_str(bytes.clone()).expect("ascii is utf-8");
                return CssCodeUnits { codes: CodeUnits::Bytes(bytes.clone()), text, utf8: None };
            }
            // TextDecoder: the byte order mark is removed
            let body = bytes.strip_prefix(&[0xef, 0xbb, 0xbf][..]).unwrap_or(bytes);
            if body.len() == bytes.len() {
                if let Some(utf8) = scan_utf8(body, body.len() >> DENSE_SHIFT) {
                    let text = rc_bytes_to_str(bytes.clone()).expect("valid utf-8");
                    return CssCodeUnits { codes: CodeUnits::Bytes(bytes.clone()), text, utf8: Some(Rc::new(utf8)) };
                }
            } else if body.is_ascii() || scan_utf8(body, body.len() >> DENSE_SHIFT).is_some() {
                // a byte order mark: the body is copied
                let text: Rc<str> = Rc::from(std::str::from_utf8(body).expect("valid utf-8"));
                let utf8 = if body.is_ascii() { None } else { scan_utf8(body, usize::MAX).map(Rc::new) };
                return CssCodeUnits { codes: CodeUnits::Bytes(rc_str_to_bytes(text.clone())), text, utf8 };
            }
            // TextDecoder: lossy utf-8
            let text: Rc<str> = Rc::from(String::from_utf8_lossy(body).as_ref());
            if text.is_ascii() {
                return CssCodeUnits { codes: CodeUnits::Bytes(rc_str_to_bytes(text.clone())), text, utf8: None };
            }
            CssCodeUnits { codes: CodeUnits::Utf16(utf16_units(&text)), text, utf8: None }
        }
    }
}
