//! Port of `src/parser/utils/text.ts`.

use std::borrow::Cow;

/// `fontSize` -> `font-size`
pub fn dasherize(value: &str) -> String {
    let mut result = String::with_capacity(value.len() + 4);
    for c in value.chars() {
        if c.is_ascii_uppercase() {
            result.push('-');
            result.push(c.to_ascii_lowercase());
        } else {
            result.push(c);
        }
    }
    result
}

/// `font-size` -> `fontSize`
pub fn camelize(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut result = String::with_capacity(value.len());
    let mut i = 0;
    while i < value.len() {
        if bytes[i] == b'-' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_lowercase() {
            result.push(bytes[i + 1].to_ascii_uppercase() as char);
            i += 2;
        } else {
            let c = value[i..].chars().next().unwrap();
            result.push(c);
            i += c.len_utf8();
        }
    }
    result
}

/// lowercase string, like `String.prototype.toLowerCase()`. the string is borrowed when it has no uppercase letter
pub fn lowercase(value: &str) -> Cow<'_, str> {
    if value.bytes().any(|b| b.is_ascii_uppercase() || b > 0x7f) {
        Cow::Owned(to_lower_case(value))
    } else {
        Cow::Borrowed(value)
    }
}

/// `String.prototype.toLowerCase()`
pub fn to_lower_case(value: &str) -> String {
    if value.is_ascii() {
        value.to_ascii_lowercase()
    } else {
        value.to_lowercase()
    }
}

/// compare ignoring the case of the ascii letters
pub fn equals_ignore_case(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.eq_ignore_ascii_case(b)
}

fn is_name_code(code: u8) -> bool {
    code.is_ascii_alphanumeric() || code == b'-' || code == b'_' || code >= 0x80
}

fn is_space_code(code: u8) -> bool {
    code == b' ' || (0x9..=0xd).contains(&code)
}

/// index of the end of a string or of an url that is not quoted. `close`: the closing quote or parenthesis
fn skip_to(value: &[u8], mut index: usize, close: u8) -> usize {
    while index < value.len() && value[index] != close {
        index += if value[index] == b'\\' { 2 } else { 1 };
    }
    (index + 1).min(value.len())
}

/// remove the comments of a selector or of the prelude of an at-rule, and the whitespace that is redundant without them.
/// the strings, the urls and the escape sequences are not changed
///
/// - `preserve_license`: keep the comments that start with `/*!`
/// - `selector`: two names that are only separated by a comment are still separated by an empty comment in a selector,
///   whitespace would be a combinator. they are separated by whitespace in the prelude of an at-rule
pub fn strip_comments(source: &str, preserve_license: bool, selector: bool) -> String {
    let value = source.as_bytes();
    let length = value.len();
    let at = |i: usize| value.get(i).copied().unwrap_or(0);
    let mut result: Vec<u8> = Vec::with_capacity(length);
    // a comment was removed since the last character that is not whitespace
    let mut removed = false;
    // whitespace is redundant: at the start, after whitespace, a comma or an opening parenthesis
    let mut space = true;
    // the length of the result without the trailing whitespace, when `space` is true
    let mut mark = 0;
    // the last character is part of a name, is a closing parenthesis
    let mut name = false;
    let mut close = false;
    let mut i = 0;
    while i < length {
        let code = value[i];
        let mut end = i + 1;
        if is_space_code(code) {
            if !removed || !space {
                if !space {
                    mark = result.len();
                    space = true;
                }
                result.push(code);
            }
            i = end;
            continue;
        }
        let mut is_name = is_name_code(code);
        if code == b'/' && at(end) == b'*' {
            end = source.get(i + 2..).and_then(|rest| rest.find("*/")).map_or(length, |index| i + index + 4);
            if !preserve_license || at(i + 2) != b'!' {
                removed = true;
                // one whitespace is kept before the comment
                if space {
                    result.truncate(mark + 1);
                }
                i = end;
                continue;
            }
        } else if code == b'\\' {
            // an escape sequence, the whitespace that ends it is not a separator: `\31 a`
            is_name = true;
            while end < length && end < i + 7 && value[end].is_ascii_hexdigit() {
                end += 1;
            }
            if end == i + 1 {
                end = (i + 2).min(length);
            } else if end < length && is_space_code(value[end]) {
                end += 1;
            }
        } else if code == b'"' || code == b'\'' {
            end = skip_to(value, end, code);
        } else if code == b'(' && result.len() >= 3 && result[result.len() - 3..].eq_ignore_ascii_case(b"url") {
            let mut next = end;
            while is_space_code(at(next)) {
                next += 1;
            }
            if at(next) != b'"' && at(next) != b'\'' {
                end = skip_to(value, next, b')');
            }
        }
        if removed {
            if code == b',' || code == b')' {
                if space {
                    result.truncate(mark);
                }
            } else if !space {
                if name && is_name {
                    result.extend_from_slice(if selector { b"/**/" } else { b" " });
                } else if !selector && ((close && is_name) || (name && code == b'(')) {
                    result.push(b' ');
                }
            }
        }
        result.extend_from_slice(&value[i..end]);
        removed = false;
        space = code == b',' || (code == b'(' && end == i + 1);
        mark = result.len();
        name = is_name;
        close = code == b')';
        i = end;
    }
    if removed && space {
        result.truncate(mark);
    }
    String::from_utf8(result).unwrap_or_else(|_| source.to_string())
}
