//! Nesting-depth limit for the readers whose parsers recurse once per
//! level of input nesting (the PMXML element tree and the XER calendar
//! structured text). Deeper input is refused with
//! [`MppError::NestingTooDeep`](crate::MppError::NestingTooDeep).

/// Deepest nesting the recursive parsers accept. Real schedule files stay
/// far below it: P6 nests by schema rather than by data, so their depth
/// stays near 10.
pub const MAX_NESTING_DEPTH: usize = 128;

/// Deepest WBS hierarchy (outline level, as the readers number it) the
/// readers accept. Every task carries the full WBS code of its branch, so
/// this also bounds how many parts a code has. Real schedules stay far
/// below it.
pub const MAX_OUTLINE_DEPTH: usize = 1024;

/// Most bytes of WBS codes the reader may build for one file: the total
/// length of the codes it writes into tasks (P6: every task's code; MPP:
/// the codes it numbers itself, not ones stored in the file). Each task
/// carries the full code of its branch, so this bounds the memory that
/// copying codes down a hierarchy can take. Real schedules use a tiny
/// fraction of it.
pub const MAX_WBS_TEXT_BYTES: usize = 64 * 1024 * 1024;

/// Add `bytes` of WBS text to `total`, or refuse once the file's text would
/// exceed [`MAX_WBS_TEXT_BYTES`]. Called before the text is built.
pub(crate) fn charge_wbs_text(
    total: &mut usize,
    bytes: usize,
    context: &'static str,
) -> crate::error::MppResult<()> {
    match total.checked_add(bytes) {
        Some(sum) if sum <= MAX_WBS_TEXT_BYTES => {
            *total = sum;
            Ok(())
        }
        _ => Err(crate::MppError::OutputTooLarge {
            context,
            limit: MAX_WBS_TEXT_BYTES,
        }),
    }
}

/// Deepest element nesting in `text`, measured without recursion and
/// without building a tree. Scanning stops as soon as the depth exceeds
/// `stop_above`, so the result is then `stop_above + 1`.
///
/// The count is never lower than the depth `roxmltree` reaches while
/// parsing the same text: comments, CDATA sections and processing
/// instructions end exactly where `roxmltree` ends them, `<!...>`
/// declarations (which `roxmltree` rejects) end at the next `>`, quoted
/// attribute values are skipped, and a self-closing tag adds no depth. Wherever the two could read malformed markup
/// differently, this scan counts the higher depth or `roxmltree` stops
/// with an error first.
pub(crate) fn xml_nesting_depth(text: &str, stop_above: usize) -> usize {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut depth = 0usize;
    let mut deepest = 0usize;
    let mut i = 0usize;

    // Index just past the first `pattern` at or after `from` (or the end).
    let skip_past = |from: usize, pattern: &[u8]| -> usize {
        bytes
            .get(from..)
            .and_then(|rest| rest.windows(pattern.len()).position(|w| w == pattern))
            .map_or(len, |p| from + p + pattern.len())
    };

    while i < len {
        let Some(offset) = bytes[i..].iter().position(|&b| b == b'<') else {
            break;
        };
        let start = i + offset;
        let rest = &bytes[start..];
        if rest.starts_with(b"<!--") {
            // As roxmltree does: the opener's `--` never closes it.
            i = skip_past(start + 4, b"-->");
        } else if rest.starts_with(b"<![CDATA[") {
            i = skip_past(start + 9, b"]]>");
        } else if rest.starts_with(b"<?") {
            i = skip_past(start + 1, b"?>");
        } else if rest.starts_with(b"<!") {
            i = skip_past(start + 2, b">");
        } else if rest.starts_with(b"</") {
            depth = depth.saturating_sub(1);
            i = skip_past(start + 2, b">");
        } else {
            // Start tag: find its closing `>` outside quoted values.
            let mut j = start + 1;
            let mut quote: Option<u8> = None;
            let mut last_unquoted = 0u8;
            while j < len {
                let b = bytes[j];
                match quote {
                    Some(q) if b == q => quote = None,
                    Some(_) => {}
                    None if b == b'"' || b == b'\'' => quote = Some(b),
                    None if b == b'>' => break,
                    None => {}
                }
                if quote.is_none() && b != b'"' && b != b'\'' {
                    last_unquoted = b;
                }
                j += 1;
            }
            let self_closing = j < len && last_unquoted == b'/';
            if !self_closing {
                depth += 1;
                if depth > deepest {
                    deepest = depth;
                    if deepest > stop_above {
                        return deepest;
                    }
                }
            }
            i = j + 1;
        }
    }
    deepest
}

/// Full depth of `text` with no early stop. Test support only.
#[doc(hidden)]
pub fn xml_nesting_depth_full(text: &str) -> usize {
    xml_nesting_depth(text, usize::MAX - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn depth(text: &str) -> usize {
        xml_nesting_depth_full(text)
    }

    #[test]
    fn counts_elements_and_ignores_self_closing() {
        assert_eq!(depth(""), 0);
        assert_eq!(depth("<a/>"), 0);
        assert_eq!(depth("<a></a>"), 1);
        assert_eq!(depth("<a><b><c/></b><b/></a>"), 2);
        assert_eq!(depth("<?xml version=\"1.0\"?><a><b x='1'/></a>"), 1);
    }

    #[test]
    fn skips_comments_cdata_and_quoted_values() {
        assert_eq!(depth("<a><!-- <b><c> --></a>"), 1);
        // A comment ends only at a `-->` after its opener.
        assert_eq!(depth("<a><!--> <c x=\" --> <b><b></b></b> \" ></a>"), 3);
        assert_eq!(depth("<a><!---> --> <b></b></a>"), 2);
        assert_eq!(depth("<a><![CDATA[<b><c>]]></a>"), 1);
        assert_eq!(depth("<a x=\"<b>\" y='>'><c></c></a>"), 2);
        assert_eq!(depth("<a x=\"/\"></a>"), 1);
    }

    #[test]
    fn stops_once_over_the_limit() {
        let text = "<a>".repeat(10);
        assert_eq!(xml_nesting_depth(&text, 3), 4);
        assert_eq!(xml_nesting_depth(&text, 20), 10);
    }
}
