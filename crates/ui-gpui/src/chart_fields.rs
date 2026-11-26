//! Bounded discovery of chartable values in a selected payload.

use crate::chart_data::{MAX_NUMERIC_PAYLOAD_BYTES, numeric_json_value, numeric_payload};
use crate::json_entries::{self, Json};

// Formatting a small but deeply nested payload can greatly expand its text.
const MAX_FORMATTED_BYTES: usize = 64 * MAX_NUMERIC_PAYLOAD_BYTES;
const MAX_FIELDS: usize = 64;
const MAX_DEPTH: usize = 32;
const MAX_PATH_BYTES: usize = 512;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct ChartField {
    pub(super) line: usize,
    pub(super) path: String,
}

pub(super) enum ChartablePayload {
    Scalar,
    Json {
        pretty: String,
        fields: Vec<ChartField>,
    },
    Other,
}

/// Discover paths in the displayed JSON, not in the broker's original line
/// layout. The diff and plain view both use serde_json's pretty representation.
pub(super) fn inspect(payload: &str) -> ChartablePayload {
    // Core checks the original payload length too; formatted JSON may exceed it.
    if payload.len() > MAX_FORMATTED_BYTES {
        return ChartablePayload::Other;
    }
    if numeric_payload(payload.as_bytes(), None).is_some() {
        return ChartablePayload::Scalar;
    }
    let Some(value) = json_entries::structured(payload) else {
        return ChartablePayload::Other;
    };
    let Ok(pretty) = serde_json::to_string_pretty(&value) else {
        return ChartablePayload::Other;
    };
    let mut fields = Vec::new();
    let mut line = 1;
    visit(&value, Some(""), 0, &mut line, &mut fields);
    ChartablePayload::Json { pretty, fields }
}

fn visit(
    value: &Json,
    path: Option<&str>,
    depth: usize,
    line: &mut usize,
    out: &mut Vec<ChartField>,
) {
    if out.len() >= MAX_FIELDS {
        return;
    }
    // An unsupported key or deep branch cannot produce a button but still
    // occupies lines in the pretty output, so keep counting through it.
    let path = path.filter(|_| depth <= MAX_DEPTH);
    match value {
        Json::Object(object) => {
            for (index, (key, value)) in object.iter().enumerate() {
                *line += 1;
                let unique = index.checked_sub(1).is_none_or(|i| object[i].0 != *key)
                    && object.get(index + 1).is_none_or(|entry| entry.0 != *key);
                let next = path.filter(|_| !key.is_empty() && unique).map(|path| {
                    let mut next = String::with_capacity(path.len() + key.len() + 1);
                    next.push_str(path);
                    if !path.is_empty() {
                        next.push('.');
                    }
                    for ch in key.chars() {
                        if matches!(ch, '.' | '\\' | '[' | ']') {
                            next.push('\\');
                        }
                        next.push(ch);
                    }
                    next
                });
                visit(
                    value,
                    next.as_deref().filter(|p| p.len() <= MAX_PATH_BYTES),
                    depth + 1,
                    line,
                    out,
                );
            }
            *line += usize::from(!object.is_empty());
        }
        Json::Array(array) => {
            for (index, value) in array.iter().enumerate() {
                *line += 1;
                let next = path.map(|path| format!("{path}[{index}]"));
                visit(
                    value,
                    next.as_deref().filter(|p| p.len() <= MAX_PATH_BYTES),
                    depth + 1,
                    line,
                    out,
                );
            }
            *line += usize::from(!array.is_empty());
        }
        Json::Scalar(value) => {
            if let Some(path) = path
                && numeric_json_value(value).is_some()
            {
                out.push(ChartField {
                    line: *line,
                    path: path.to_owned(),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(payload: &str) -> Vec<ChartField> {
        match inspect(payload) {
            ChartablePayload::Json { fields, .. } => fields,
            _ => Vec::new(),
        }
    }

    #[test]
    fn discovers_nested_scalars_with_resolvable_escaped_paths() {
        let input = r#"{"a.b":{"x[y]\\z":[true,"off","2,5",null,"not numeric"]},"plain":4}"#;
        let ChartablePayload::Json { pretty, fields } = inspect(input) else {
            panic!("expected structured JSON")
        };
        let expected = [
            (4, "true", 1.),
            (5, "off", 0.),
            (6, "2,5", 2.5),
            (11, "plain", 4.),
        ];
        assert_eq!(fields.len(), expected.len());
        for (field, (line, text, value)) in fields.iter().zip(expected) {
            assert_eq!(field.line, line);
            assert!(pretty.lines().nth(line - 1).unwrap().contains(text));
            assert_eq!(
                numeric_payload(input.as_bytes(), Some(&field.path)),
                Some(value)
            );
        }
        assert_eq!(fields[2].path, r"a\.b.x\[y\]\\z[2]");
        assert!(matches!(inspect("ON"), ChartablePayload::Scalar));
        assert!(matches!(inspect(r#""3.5""#), ChartablePayload::Scalar));
    }

    #[test]
    fn upstream_dotted_keys_resolve_as_one_object_member() {
        let input = r#"{"timestamp":1669287571901,"values":{"Demo.Dynamic.Scalar.Int16":"13963","2258":"1669287571807","Demo.Massfolder_Dynamic.Variable0000":"13963","Demo.Dynamic.Scalar.Byte":"139"}}"#;
        let fields = fields(input);
        for (path, expected) in [
            (r"values.Demo\.Dynamic\.Scalar\.Int16", 13963.0),
            ("values.2258", 1669287571807.0),
            (r"values.Demo\.Massfolder_Dynamic\.Variable0000", 13963.0),
            (r"values.Demo\.Dynamic\.Scalar\.Byte", 139.0),
        ] {
            assert!(fields.iter().any(|field| field.path == path));
            assert_eq!(
                numeric_payload(input.as_bytes(), Some(path)),
                Some(expected)
            );
        }
    }

    #[test]
    fn enforces_input_field_depth_and_path_bounds() {
        assert!(matches!(
            inspect(&"1".repeat(MAX_FORMATTED_BYTES + 1)),
            ChartablePayload::Other
        ));
        let many = format!("[{}]", vec!["1"; 100].join(","));
        assert_eq!(fields(&many).len(), MAX_FIELDS);
        let too_deep = format!(
            "{}1{}",
            "[".repeat(MAX_DEPTH + 1),
            "]".repeat(MAX_DEPTH + 1)
        );
        assert!(fields(&too_deep).is_empty());
        let boundary = format!("{}1{}", "[".repeat(MAX_DEPTH), "]".repeat(MAX_DEPTH));
        assert_eq!(fields(&boundary).len(), 1);
        let long_key = format!("{{\"{}\":1}}", "x".repeat(MAX_PATH_BYTES + 1));
        assert!(fields(&long_key).is_empty());
        assert!(fields(r#"{"":1}"#).is_empty());
    }

    #[test]
    fn unsupported_branches_and_empty_containers_still_count_display_lines() {
        let input = r#"{"":{"hidden":[1,2]},"empty":[],"obj":{},"z":3}"#;
        let ChartablePayload::Json { pretty, fields } = inspect(input) else {
            panic!("expected JSON")
        };
        assert_eq!(fields.len(), 1);
        assert_eq!(fields[0].path, "z");
        assert_eq!(
            pretty.lines().nth(fields[0].line - 1).unwrap().trim(),
            r#""z": 3"#
        );
    }

    #[test]
    fn duplicate_keys_remain_visible_but_cannot_produce_ambiguous_chart_paths() {
        let input = r#"{"x":1,"x":2,"outer":{"dup":{"a":1},"dup":{"a":2},"ok":3},"safe":4}"#;
        let ChartablePayload::Json { pretty, fields } = inspect(input) else {
            panic!("expected JSON")
        };
        assert_eq!(pretty.matches("\"x\":").count(), 2);
        assert_eq!(pretty.matches("\"dup\":").count(), 2);
        assert_eq!(
            fields.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(),
            ["outer.ok", "safe"]
        );
        for field in fields {
            assert!(
                pretty
                    .lines()
                    .nth(field.line - 1)
                    .unwrap()
                    .contains(field.path.rsplit('.').next().unwrap())
            );
        }
    }
}
