use percent_encoding::percent_decode_str;
use reqwest::header::{HeaderMap, CONTENT_DISPOSITION};
use reqwest::Url;

use crate::valid_file_name;

pub(super) fn suggest(headers: &HeaderMap, url: &Url) -> String {
    let mut dispositions = headers.get_all(CONTENT_DISPOSITION).iter();
    let name = dispositions.next().and_then(|header| {
        if dispositions.next().is_some() {
            return None;
        }
        // Many sites send the name as plain UTF-8, which browsers accept.
        disposition_name(std::str::from_utf8(header.as_bytes()).ok()?)
    });
    name.unwrap_or_else(|| from_url(url))
}

pub(crate) fn from_url(url: &Url) -> String {
    url.path_segments()
        .and_then(|mut parts| parts.next_back())
        .and_then(|component| percent_decode_str(component).decode_utf8().ok())
        .and_then(|decoded| checked_name(&decoded))
        .unwrap_or_else(|| "download".to_owned())
}

fn disposition_name(header: &str) -> Option<String> {
    let (kind, mut remaining) = header.split_once(';')?;
    if !is_token(kind.trim()) {
        return None;
    }

    let mut plain = None;
    let mut extended = None;
    while !remaining.trim().is_empty() {
        let (name, remainder) = remaining.split_once('=')?;
        let name = name.trim();
        if !is_token(name) {
            return None;
        }
        let (value, rest, quoted) = parameter_value(remainder.trim_start())?;
        remaining = rest;
        if name.eq_ignore_ascii_case("filename*") {
            if extended.is_some() {
                return None;
            }
            extended = Some((!quoted).then(|| extended_name(value)).flatten());
        } else if name.eq_ignore_ascii_case("filename") {
            if plain.is_some() {
                return None;
            }
            plain = Some(if quoted || is_token(value) {
                checked_name(value)
            } else {
                None
            });
        }
    }

    extended.flatten().or_else(|| plain.flatten())
}

fn parameter_value(input: &str) -> Option<(&str, &str, bool)> {
    let Some(quoted) = input.strip_prefix('"') else {
        let (value, rest) = input.split_once(';').unwrap_or((input, ""));
        return Some((value.trim_end(), rest, false));
    };

    let mut chars = quoted.char_indices();
    while let Some((index, character)) = chars.next() {
        if character == '\\' {
            chars.next()?;
        } else if character == '"' {
            let remainder = quoted[index + 1..].trim_start();
            let rest = if remainder.is_empty() {
                ""
            } else {
                remainder.strip_prefix(';')?
            };
            // Keep escapes intact. The filename validator rejects backslashes
            // instead of interpreting them as escapes or path separators.
            return Some((&quoted[..index], rest, true));
        }
    }
    None
}

fn extended_name(value: &str) -> Option<String> {
    let (encoding, value) = value.split_once('\'')?;
    let (language, value) = value.split_once('\'')?;
    if !encoding.eq_ignore_ascii_case("utf-8")
        || !language
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        || !valid_extended_encoding(value)
    {
        return None;
    }
    let decoded = percent_decode_str(value).decode_utf8().ok()?;
    checked_name(&decoded)
}

fn valid_extended_encoding(value: &str) -> bool {
    let mut bytes = value.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            if !bytes.next().is_some_and(|digit| digit.is_ascii_hexdigit())
                || !bytes.next().is_some_and(|digit| digit.is_ascii_hexdigit())
            {
                return false;
            }
        } else if !byte.is_ascii_alphanumeric() && !b"!#$&+-.^_\x60|~".contains(&byte) {
            return false;
        }
    }
    true
}

fn is_token(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_\x60|~".contains(&byte))
}

fn checked_name(value: &str) -> Option<String> {
    let value = value.trim();
    valid_file_name(value).then(|| value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_safe_utf8_and_preserves_valid_quoted_names() {
        assert_eq!(
            disposition_name("attachment; filename=\"a;b.txt\"; FileName*=UTF-8'en'%E2%82%AC.txt")
                .as_deref(),
            Some("€.txt")
        );
        assert_eq!(
            disposition_name("inline; name=\"x;y\"; FILENAME=\"a;b.txt\"").as_deref(),
            Some("a;b.txt")
        );
        assert_eq!(
            disposition_name("attachment; filename*=UTF-8''%A; filename=a%20b.txt").as_deref(),
            Some("a%20b.txt")
        );
    }

    #[test]
    fn rejects_ambiguous_and_unsafe_names() {
        assert!(disposition_name("attachment; filename=one; filename=two").is_none());
        assert!(disposition_name("attachment; filename=\"..\\report.txt\"").is_none());
        assert!(disposition_name("attachment; filename*=UTF-8''..%2Freport.txt").is_none());
        assert!(disposition_name("attachment; filename=NUL.txt").is_none());
    }
}
