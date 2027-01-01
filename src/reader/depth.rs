//! Nesting-depth and size limits for the readers whose parsers recurse once per
//! level of input nesting (the PMXML element tree and the XER calendar
//! structured text). Deeper input is refused with
//! [`MppError::NestingTooDeep`](crate::MppError::NestingTooDeep).

use std::cell::Cell;

use crate::error::corrupt;

/// Deepest nesting the recursive parsers accept. Real schedule files stay
/// far below it: P6 nests by schema rather than by data, so their depth
/// stays near 10.
pub const MAX_NESTING_DEPTH: usize = 128;

/// Most XML namespace declarations that may be in scope at one element:
/// its own plus those of the elements around it. The XML parser copies the
/// bindings in scope for every element that declares one, so this bounds
/// the time and memory they can take. P6 declares one or two, on the root.
pub(crate) const MAX_NAMESPACES_IN_SCOPE: usize = 128;

/// Most attributes one XML element may have. The XML parser compares each
/// attribute of an element with the others. PMXML keeps its data in
/// elements, not attributes.
pub(crate) const MAX_ATTRIBUTES_PER_ELEMENT: usize = 1024;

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

/// Bytes of repeated text a file may produce for each byte of its own size,
/// and on top of that whatever its size.
///
/// Some text is stored once and copied into every place that refers to it:
/// a custom field alias or lookup value, the name of a repeating calendar
/// exception, the Activity ID at the far end of a link. This keeps the
/// output, and the memory it takes, in proportion to the file.
const TEXT_PER_FILE_BYTE: usize = 16;
const TEXT_ALLOWANCE: usize = 1024 * 1024;

/// Counts the text copied from one file. One budget is shared by everything
/// that copies text from it.
pub(crate) struct TextBudget {
    pub(crate) used: Cell<usize>,
    pub(crate) limit: usize,
}

impl TextBudget {
    pub(crate) fn for_file(len: usize) -> TextBudget {
        TextBudget {
            used: Cell::new(0),
            limit: len
                .saturating_mul(TEXT_PER_FILE_BYTE)
                .saturating_add(TEXT_ALLOWANCE),
        }
    }

    /// Refuse `bytes` more of text if they are over the limit, without
    /// counting them. `context` names the text in the error.
    pub(crate) fn check(
        &self,
        context: &'static str,
        bytes: usize,
    ) -> crate::error::MppResult<usize> {
        match self.used.get().checked_add(bytes) {
            Some(total) if total <= self.limit => Ok(total),
            _ => Err(crate::MppError::OutputTooLarge {
                context,
                limit: self.limit,
            }),
        }
    }

    /// Count `bytes` of text, or refuse them. Called before the copy.
    pub(crate) fn charge(
        &self,
        context: &'static str,
        bytes: usize,
    ) -> crate::error::MppResult<()> {
        self.used.set(self.check(context, bytes)?);
        Ok(())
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
    // Without limits on names the scan has no error to return.
    scan_xml(text, stop_above, usize::MAX, usize::MAX).unwrap_or_default()
}

/// Refuse `text` if the XML parser would need too much stack, time or
/// memory for it: nesting deeper than [`MAX_NESTING_DEPTH`], more than
/// [`MAX_NAMESPACES_IN_SCOPE`] namespace declarations in scope, or more
/// than [`MAX_ATTRIBUTES_PER_ELEMENT`] attributes on one element. Takes
/// time linear in the length of `text`.
pub(crate) fn check_xml(text: &str, context: &'static str) -> crate::error::MppResult<()> {
    let depth = scan_xml(
        text,
        MAX_NESTING_DEPTH,
        MAX_NAMESPACES_IN_SCOPE,
        MAX_ATTRIBUTES_PER_ELEMENT,
    )
    .map_err(|e| match e {
        TooMany::Namespaces => corrupt(format!(
            "{context} has more than {MAX_NAMESPACES_IN_SCOPE} namespace declarations in scope"
        )),
        TooMany::Attributes => corrupt(format!(
            "{context} has an element with more than {MAX_ATTRIBUTES_PER_ELEMENT} attributes"
        )),
    })?;
    if depth > MAX_NESTING_DEPTH {
        return Err(crate::MppError::NestingTooDeep {
            context,
            limit: MAX_NESTING_DEPTH,
        });
    }
    Ok(())
}

/// Which limit on names [`scan_xml`] found exceeded.
enum TooMany {
    Namespaces,
    Attributes,
}

/// Whether the attribute whose `=` follows `before` declares a namespace
/// (`xmlns` or `xmlns:prefix`).
fn declares_namespace(before: &[u8]) -> bool {
    let name = before.trim_ascii_end();
    let start = name
        .iter()
        .rposition(|b| b.is_ascii_whitespace() || matches!(b, b'"' | b'\'' | b'=' | b'<'))
        .map_or(0, |p| p + 1);
    name.get(start..).is_some_and(|n| n.starts_with(b"xmlns"))
}

/// The scan behind [`xml_nesting_depth`], which also counts attributes
/// (every unquoted `=` in a start tag) and namespace declarations.
fn scan_xml(
    text: &str,
    stop_above: usize,
    max_namespaces: usize,
    max_attributes: usize,
) -> Result<usize, TooMany> {
    // Declarations on each open element, and their sum.
    let mut declared: Vec<usize> = Vec::new();
    let mut in_scope = 0usize;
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
            in_scope -= declared.pop().unwrap_or(0);
            i = skip_past(start + 2, b">");
        } else {
            // Start tag: find its closing `>` outside quoted values.
            let mut j = start + 1;
            let mut quote: Option<u8> = None;
            let mut last_unquoted = 0u8;
            let mut attributes = 0usize;
            let mut namespaces = 0usize;
            while j < len {
                let b = bytes[j];
                match quote {
                    Some(q) if b == q => quote = None,
                    Some(_) => {}
                    None if b == b'"' || b == b'\'' => quote = Some(b),
                    None if b == b'>' => break,
                    None if b == b'=' => {
                        attributes += 1;
                        if attributes > max_attributes {
                            return Err(TooMany::Attributes);
                        }
                        if declares_namespace(&bytes[start..j]) {
                            namespaces += 1;
                            if in_scope + namespaces > max_namespaces {
                                return Err(TooMany::Namespaces);
                            }
                        }
                    }
                    None => {}
                }
                if quote.is_none() && b != b'"' && b != b'\'' {
                    last_unquoted = b;
                }
                j += 1;
            }
            let self_closing = j < len && last_unquoted == b'/';
            if !self_closing {
                declared.push(namespaces);
                in_scope += namespaces;
                depth += 1;
                if depth > deepest {
                    deepest = depth;
                    if deepest > stop_above {
                        return Ok(deepest);
                    }
                }
            }
            i = j + 1;
        }
    }
    Ok(deepest)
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

    fn root_with(n: usize, attribute: &str, rest: &str) -> String {
        let attributes: String = (0..n).map(|i| format!(" {attribute}{i} = 'v'")).collect();
        format!("<r{attributes}>{rest}</r>")
    }

    #[test]
    fn counts_namespaces_in_scope() {
        const MAX: usize = MAX_NAMESPACES_IN_SCOPE;
        let check = |text: &str| check_xml(text, "PMXML");
        assert!(check(&root_with(MAX, "xmlns:p", "")).is_ok());
        assert!(check(&root_with(MAX + 1, "xmlns:p", "")).is_err());
        // Declarations around an element count, those of siblings do not.
        let siblings = "<c xmlns='a'/><c xmlns:x=\"a\"></c>".repeat(MAX);
        assert!(check(&root_with(MAX - 1, "xmlns:p", &siblings)).is_ok());
        let err = check(&root_with(MAX, "xmlns:p", "<c xmlns='a'/>")).expect_err("over");
        assert_eq!(err.kind(), "corrupt");
        // Quoted text, comments and ordinary attributes are not declarations.
        let quoted = "<c x=\" xmlns:a='b'\"/><!-- <c xmlns:a='b'> -->".repeat(MAX + 1);
        assert!(check(&root_with(MAX, "xmlns:p", &quoted)).is_ok());
        assert!(check(&root_with(MAX + 1, "a", "")).is_ok());
    }

    #[test]
    fn counts_attributes_per_element() {
        const MAX: usize = MAX_ATTRIBUTES_PER_ELEMENT;
        assert!(check_xml(&root_with(MAX, "a", "<c a='1'/>"), "PMXML").is_ok());
        let err = check_xml(&root_with(MAX + 1, "a", ""), "PMXML").expect_err("over");
        assert_eq!(err.kind(), "corrupt");
    }

    #[test]
    fn stops_once_over_the_limit() {
        let text = "<a>".repeat(10);
        assert_eq!(xml_nesting_depth(&text, 3), 4);
        assert_eq!(xml_nesting_depth(&text, 20), 10);
    }
}
