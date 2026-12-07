//! Deterministic RON writing and tolerant reading.
//!
//! Determinism rules: a single pinned [`pretty_config`], `BTreeMap`s in the
//! data model, `-0.0` written as `0.0`, and one trailing newline.

use ron::ser::PrettyConfig;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// The one `PrettyConfig` used for every file we write.
pub fn pretty_config() -> PrettyConfig {
    PrettyConfig::new()
        .depth_limit(usize::MAX)
        .new_line("\n")
        .indentor("    ")
        .separator(" ")
        .struct_names(false)
        .separate_tuple_members(false)
        .enumerate_arrays(false)
        .compact_arrays(false)
        .compact_structs(false)
        .compact_maps(false)
        .number_suffixes(false)
        .escape_strings(true)
}

/// Serialize `value` canonically: pinned config, no negative zero, trailing newline.
pub fn to_canonical_string<T: Serialize>(value: &T) -> Result<String, String> {
    let text = ron::ser::to_string_pretty(value, pretty_config()).map_err(|e| e.to_string())?;
    let mut out = canonicalize_negative_zero(&text);
    out.push('\n');
    Ok(out)
}

/// Parse RON text. Never panics on arbitrary input.
pub fn from_str<T: DeserializeOwned>(text: &str) -> Result<T, String> {
    ron::de::from_str(text).map_err(|e| e.to_string())
}

/// Rewrite every float token `-0.0` to `0.0`, leaving string and char
/// literals untouched. Works on the serializer's output (floats always have
/// a `.0` or fraction there, and Rust's float formatting never uses an
/// exponent), so a token scan is exact.
pub fn canonicalize_negative_zero(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    let is_word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'.';
    while i < b.len() {
        match b[i] {
            q @ (b'"' | b'\'') => {
                // Copy the literal verbatim, honouring backslash escapes.
                out.push(q);
                i += 1;
                while i < b.len() {
                    let c = b[i];
                    out.push(c);
                    i += 1;
                    if c == b'\\' && i < b.len() {
                        out.push(b[i]);
                        i += 1;
                    } else if c == q {
                        break;
                    }
                }
            }
            b'-' if b[i..].starts_with(b"-0.0")
                && (i == 0 || !is_word(b[i - 1]))
                && b.get(i + 4)
                    .is_none_or(|&c| !(c.is_ascii_alphanumeric() || c == b'_' || c == b'.')) =>
            {
                out.extend_from_slice(b"0.0");
                i += 4;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    // Only ASCII bytes were removed or substituted, so UTF-8 validity is preserved.
    String::from_utf8(out).expect("canonicalization preserves UTF-8")
}
