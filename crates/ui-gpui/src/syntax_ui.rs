//! Language selection for the publish editor and message preview.

use app_core::Format;
use gpui_kit::{
    component::input::{
        EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter, Rope,
    },
    gpui::{Context, HighlightStyle, SharedString, Window},
};
use std::{ops::Range, rc::Rc};

use crate::publish_payload::PayloadInputMode;

/// Avoid parsing large payloads for coloring while preserving their full text.
const MAX_HIGHLIGHT_BYTES: usize = 256 * 1024;

/// Install an application-owned highlighter, independent of optional grammars.
pub(super) fn install_highlighter(state: &mut EditorState, cx: &mut Context<EditorState>) {
    state.set_highlighter_factory(
        Rc::new(|language| match language {
            "json" | "xml" => Some(Box::new(PayloadHighlighter {
                language: language.to_owned().into(),
                spans: Vec::new(),
            })),
            _ => None,
        }),
        cx,
    );
}

type Spans = Vec<(Range<usize>, &'static str)>;

pub(super) fn preview_highlights(
    language: &str,
    text: &str,
    resolver: &dyn HighlightStyleResolver,
) -> Vec<(Range<usize>, HighlightStyle)> {
    if text.len() > MAX_HIGHLIGHT_BYTES {
        return Vec::new();
    }
    let spans = match language {
        "json" => json_spans(text),
        "xml" => xml_spans(text),
        _ => return Vec::new(),
    };
    spans
        .into_iter()
        .filter_map(|(span, name)| Some((span, resolver.style(name)?)))
        .collect()
}

struct PayloadHighlighter {
    language: SharedString,
    spans: Spans,
}

impl InputHighlighter for PayloadHighlighter {
    fn language(&self) -> SharedString {
        self.language.clone()
    }

    fn update(
        &mut self,
        _: Option<InputEdit>,
        text: &Rope,
        _: bool,
        _: &mut Window,
        _: &mut Context<EditorState>,
    ) {
        if text.len() > MAX_HIGHLIGHT_BYTES {
            self.spans.clear();
            return;
        }
        let text = text.to_string();
        self.spans = match self.language.as_ref() {
            "json" => json_spans(&text),
            "xml" => xml_spans(&text),
            _ => Vec::new(),
        };
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let mut result = Vec::new();
        let mut cursor = range.start;
        let first = self
            .spans
            .partition_point(|(span, _)| span.end <= range.start);
        for (span, name) in &self.spans[first..] {
            if span.start >= range.end {
                break;
            }
            let start = span.start.max(range.start);
            let end = span.end.min(range.end);
            if cursor < start {
                result.push((cursor..start, HighlightStyle::default()));
            }
            if start < end {
                result.push((start..end, resolver.style(name).unwrap_or_default()));
                cursor = end;
            }
        }
        if cursor < range.end {
            result.push((cursor..range.end, HighlightStyle::default()));
        }
        result
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

fn json_spans(text: &str) -> Spans {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() {
                    match bytes[i] {
                        b'\\' => i = (i + 2).min(bytes.len()),
                        b'"' => {
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
                let mut next = i;
                while next < bytes.len() && bytes[next].is_ascii_whitespace() {
                    next += 1;
                }
                spans.push((
                    start..i,
                    if bytes.get(next) == Some(&b':') {
                        "property"
                    } else {
                        "string"
                    },
                ));
            }
            b'-' | b'0'..=b'9' => {
                i += 1;
                while i < bytes.len()
                    && matches!(bytes[i], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
                {
                    i += 1;
                }
                spans.push((start..i, "number"));
            }
            b'a'..=b'z' | b'A'..=b'Z' => {
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let word = &text[start..i];
                if matches!(word, "true" | "false") {
                    spans.push((start..i, "boolean"));
                } else if word == "null" {
                    spans.push((start..i, "constant"));
                }
            }
            b'{' | b'}' | b'[' | b']' => {
                i += 1;
                spans.push((start..i, "punctuation.bracket"));
            }
            b':' | b',' => {
                i += 1;
                spans.push((start..i, "punctuation.delimiter"));
            }
            _ => i += 1,
        }
    }
    spans
}

fn xml_spans(text: &str) -> Spans {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    let mut in_tag = false;
    let mut tag_name = false;
    while i < bytes.len() {
        let start = i;
        if !in_tag && bytes[i..].starts_with(b"<!--") {
            i = text[i + 4..]
                .find("-->")
                .map_or(bytes.len(), |end| i + 4 + end + 3);
            spans.push((start..i, "comment"));
        } else if !in_tag && bytes[i..].starts_with(b"<![CDATA[") {
            i = text[i + 9..]
                .find("]]>")
                .map_or(bytes.len(), |end| i + 9 + end + 3);
            spans.push((start..i, "string"));
        } else if bytes[i] == b'<' {
            i += 1;
            if matches!(bytes.get(i), Some(b'/' | b'?' | b'!')) {
                i += 1;
            }
            spans.push((start..i, "punctuation.bracket"));
            in_tag = true;
            tag_name = true;
        } else if in_tag
            && (bytes[i] == b'>'
                || (matches!(bytes[i], b'/' | b'?') && bytes.get(i + 1) == Some(&b'>')))
        {
            i += if bytes[i] == b'>' { 1 } else { 2 };
            spans.push((start..i, "punctuation.bracket"));
            in_tag = false;
        } else if in_tag && matches!(bytes[i], b'\'' | b'"') {
            let quote = bytes[i];
            i += 1;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
            spans.push((start..i, "string"));
        } else if in_tag
            && (bytes[i].is_ascii_alphabetic()
                || matches!(bytes[i], b'_' | b':')
                || bytes[i] >= 128)
        {
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric()
                    || matches!(bytes[i], b'_' | b':' | b'-' | b'.')
                    || bytes[i] >= 128)
            {
                i += 1;
            }
            spans.push((start..i, if tag_name { "tag" } else { "attribute" }));
            tag_name = false;
        } else if bytes[i] == b'&' {
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'#' | b'x'))
            {
                i += 1;
            }
            if bytes.get(i) == Some(&b';') {
                i += 1;
                spans.push((start..i, "constant"));
            }
        } else {
            i += 1;
        }
    }
    spans
}

pub(super) fn language_for_publish(mode: PayloadInputMode, bytes: usize) -> &'static str {
    if bytes > MAX_HIGHLIGHT_BYTES {
        return "text";
    }
    match mode {
        PayloadInputMode::Json => "json",
        PayloadInputMode::Xml => "xml",
        PayloadInputMode::Utf8 | PayloadInputMode::Hex | PayloadInputMode::Base64 => "text",
    }
}

pub(super) fn language_for_preview(format: Format, text: &str) -> &'static str {
    if text.len() > MAX_HIGHLIGHT_BYTES {
        return "text";
    }
    match format {
        Format::Json => "json",
        Format::Utf8 => {
            let trimmed = text.trim();
            if !trimmed.is_empty() && serde_json::from_str::<serde_json::Value>(trimmed).is_ok() {
                "json"
            } else if looks_like_xml(trimmed) {
                "xml"
            } else {
                "text"
            }
        }
        Format::Raw | Format::Hex | Format::Base64 => "text",
    }
}

fn looks_like_xml(text: &str) -> bool {
    let Some(after_open) = text.strip_prefix('<') else {
        return false;
    };
    // XML names start with a letter, underscore or colon; declarations and
    // comments begin with '?' or '!'. Require a closing delimiter as well.
    after_open
        .chars()
        .next()
        .is_some_and(|c| c.is_alphabetic() || matches!(c, '_' | ':' | '?' | '!'))
        && after_open.contains('>')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens<'a>(text: &'a str, spans: &Spans) -> Vec<(&'a str, &'static str)> {
        spans
            .iter()
            .map(|(range, kind)| (&text[range.clone()], *kind))
            .collect()
    }

    #[test]
    fn colors_json_keys_strings_numbers_and_literals() {
        let text = r#"{"temperature":-1.5e+2,"label":"é\"x","ok":true,"v":null}"#;
        let spans = json_spans(text);
        let values = tokens(text, &spans);
        assert!(values.contains(&(r#""temperature""#, "property")));
        assert!(values.contains(&("-1.5e+2", "number")));
        assert!(values.contains(&(r#""é\"x""#, "string")));
        assert!(values.contains(&("true", "boolean")));
        assert!(values.contains(&("null", "constant")));
    }

    #[test]
    fn colors_xml_tags_attributes_strings_comments_and_cdata() {
        let text = "<温度 unit=\"°C\"><!-- hi --><![CDATA[<x>]]></温度>";
        let spans = xml_spans(text);
        let values = tokens(text, &spans);
        assert!(values.contains(&("温度", "tag")));
        assert!(values.contains(&("unit", "attribute")));
        assert!(values.contains(&("\"°C\"", "string")));
        assert!(values.contains(&("<!-- hi -->", "comment")));
        assert!(values.contains(&("<![CDATA[<x>]]>", "string")));
        assert!(
            spans
                .windows(2)
                .all(|pair| pair[0].0.end <= pair[1].0.start)
        );
    }

    #[test]
    fn publish_mode_selects_the_language_without_validating_in_progress_text() {
        assert_eq!(language_for_publish(PayloadInputMode::Json, 1), "json");
        assert_eq!(language_for_publish(PayloadInputMode::Xml, 1), "xml");
        for mode in [
            PayloadInputMode::Utf8,
            PayloadInputMode::Hex,
            PayloadInputMode::Base64,
        ] {
            assert_eq!(language_for_publish(mode, 1), "text");
        }
    }

    #[test]
    fn detects_structured_utf8_previews_and_respects_binary_encodings() {
        assert_eq!(language_for_preview(Format::Utf8, "  {\"x\": 1}  "), "json");
        assert_eq!(language_for_preview(Format::Utf8, "[true, null]"), "json");
        assert_eq!(
            language_for_preview(Format::Utf8, "<root id=\"1\"/>"),
            "xml"
        );
        assert_eq!(
            language_for_preview(Format::Utf8, "<?xml version=\"1.0\"?>"),
            "xml"
        );
        assert_eq!(language_for_preview(Format::Utf8, "< 10"), "text");
        assert_eq!(language_for_preview(Format::Utf8, "{unfinished"), "text");
        assert_eq!(language_for_preview(Format::Hex, "{\"x\": 1}"), "text");
        assert_eq!(language_for_preview(Format::Json, "{unfinished"), "json");
    }

    #[test]
    fn bounds_highlighting_by_utf8_bytes() {
        assert_eq!(
            language_for_publish(PayloadInputMode::Json, MAX_HIGHLIGHT_BYTES),
            "json"
        );
        assert_eq!(
            language_for_publish(PayloadInputMode::Json, MAX_HIGHLIGHT_BYTES + 1),
            "text"
        );
        let xml = format!("<x>{}</x>", "é".repeat(MAX_HIGHLIGHT_BYTES / 2));
        assert_eq!(language_for_preview(Format::Utf8, &xml), "text");
        assert_eq!(language_for_preview(Format::Json, &xml), "text");
    }
}
