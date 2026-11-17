//! Bounded discovery of chartable values in a selected payload.

use crate::chart_data::numeric_payload;
use serde_json::Value;

const MAX_INPUT_BYTES: usize = 64 * 1024;
const MAX_FIELDS: usize = 64;
const MAX_DEPTH: usize = 32;
const MAX_PATH_BYTES: usize = 512;

/// Return chartable scalar values and paths understood by `numeric_payload`.
/// An empty path represents the complete scalar payload.
pub fn numeric_fields(payload: &str) -> Vec<(String, f64)> {
    if payload.len() > MAX_INPUT_BYTES {
        return Vec::new();
    }
    if let Some(value) = numeric_payload(payload.as_bytes(), None) {
        return vec![(String::new(), value)];
    }
    let Ok(value) = serde_json::from_str::<Value>(payload) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    visit(&value, "", 0, &mut result);
    result
}

fn visit(value: &Value, path: &str, depth: usize, out: &mut Vec<(String, f64)>) {
    if out.len() >= MAX_FIELDS || depth > MAX_DEPTH {
        return;
    }
    match value {
        Value::Object(object) => {
            if depth == MAX_DEPTH {
                return;
            }
            for (key, value) in object {
                // The path parser cannot represent an empty key.
                if key.is_empty() {
                    continue;
                }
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
                if next.len() <= MAX_PATH_BYTES {
                    visit(value, &next, depth + 1, out);
                }
                if out.len() >= MAX_FIELDS {
                    break;
                }
            }
        }
        Value::Array(array) => {
            if depth == MAX_DEPTH {
                return;
            }
            for (index, value) in array.iter().enumerate() {
                let next = format!("{path}[{index}]");
                if next.len() <= MAX_PATH_BYTES {
                    visit(value, &next, depth + 1, out);
                }
                if out.len() >= MAX_FIELDS {
                    break;
                }
            }
        }
        Value::Null => {}
        _ => {
            // Serialize only the scalar, then use the chart's exact conversion.
            if let Ok(scalar) = serde_json::to_string(value)
                && let Some(number) = numeric_payload(scalar.as_bytes(), None)
            {
                out.push((path.to_owned(), number));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_nested_scalars_with_resolvable_escaped_paths() {
        let input = r#"{"a.b":{"x[y]\\z":[true,"off","2,5",null,"not numeric"]},"plain":4}"#;
        let fields = numeric_fields(input);
        assert_eq!(fields.len(), 4);
        for (path, value) in &fields {
            assert_eq!(numeric_payload(input.as_bytes(), Some(path)), Some(*value));
        }
        assert!(
            fields
                .iter()
                .any(|(path, value)| path == r"a\.b.x\[y\]\\z[2]" && *value == 2.5)
        );
        assert_eq!(numeric_fields("ON"), vec![(String::new(), 1.0)]);
        assert_eq!(numeric_fields(r#""3.5""#), vec![(String::new(), 3.5)]);
    }

    #[test]
    fn enforces_input_field_depth_and_path_bounds() {
        assert!(numeric_fields(&"x".repeat(MAX_INPUT_BYTES + 1)).is_empty());
        let many = format!("[{}]", vec!["1"; 100].join(","));
        assert_eq!(numeric_fields(&many).len(), MAX_FIELDS);
        let too_deep = format!(
            "{}1{}",
            "[".repeat(MAX_DEPTH + 1),
            "]".repeat(MAX_DEPTH + 1)
        );
        assert!(numeric_fields(&too_deep).is_empty());
        let boundary = format!("{}1{}", "[".repeat(MAX_DEPTH), "]".repeat(MAX_DEPTH));
        assert_eq!(numeric_fields(&boundary).len(), 1);
        let long_key = format!("{{\"{}\":1}}", "x".repeat(MAX_PATH_BYTES + 1));
        assert!(numeric_fields(&long_key).is_empty());
        assert!(numeric_fields(r#"{"":1}"#).is_empty());
    }
}
