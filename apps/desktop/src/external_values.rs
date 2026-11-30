use std::{
    collections::VecDeque,
    fs,
    io::{self, Write as _},
    path::Path,
    sync::Mutex,
};

use decoder::{Compression, Format, Limits, decode, expand_for_file};
use gpui_kit::App;
use tempfile::TempDir;
use ui_gpui::ExternalValueOpener;

const MAX_TEMP_VALUES: usize = 16;
const XML_NODE_LIMIT: u32 = 100_000;

pub(super) fn install(cx: &mut App) {
    let values = Mutex::new(ExternalValues::default());
    cx.set_global(ExternalValueOpener::new(move |payload, compression| {
        let mut values = values.try_lock().map_err(|_| {
            io::Error::other("Another value is being opened; wait a moment and try again")
        })?;
        values.open(payload, compression, |path| open::that_detached(path))
    }));
}

#[derive(Default)]
struct ExternalValues {
    recent: VecDeque<TempDir>,
}

impl ExternalValues {
    fn open(
        &mut self,
        payload: &[u8],
        compression: Compression,
        launch: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<()> {
        let expanded = expand_for_file(payload, compression).map_err(|error| {
            io::Error::other(format!(
                "Could not decompress value: {error}. Choose Original under Decode as… to open the wire bytes."
            ))
        })?;
        let (value, validated_json) = expanded.as_ref().map_or((payload, false), |expanded| {
            (expanded.bytes.as_slice(), expanded.validated_json)
        });
        let extension = value_extension(value, validated_json);
        let mut builder = tempfile::Builder::new();
        builder.prefix("mqtt-explorer-value-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let directory = builder.tempdir()?;
        let path = directory.path().join(format!("payload.{extension}"));
        let mut file = fs::File::create_new(&path)?;
        file.write_all(value)?;
        drop(file);
        launch(&path).map_err(|error| {
            io::Error::other(format!(
                "Could not open .{extension}; check the system’s default app for .{extension} files: {error}"
            ))
        })?;
        if self.recent.len() == MAX_TEMP_VALUES {
            self.recent.pop_front();
        }
        self.recent.push_back(directory);
        Ok(())
    }
}

fn value_extension(payload: &[u8], validated_json: bool) -> &'static str {
    let Ok(text) = std::str::from_utf8(payload) else {
        return "bin";
    };
    if text
        .chars()
        .any(|ch| ch.is_control() && !matches!(ch, '\t' | '\r' | '\n'))
    {
        return "bin";
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if validated_json
        || decode(
            text.as_bytes(),
            Format::Json,
            Limits {
                max_input_bytes: text.len(),
                max_output_bytes: 0,
            },
        )
        .is_ok()
    {
        return "json";
    }
    if text.trim_start().starts_with('<')
        && roxmltree::Document::parse_with_options(
            text,
            roxmltree::ParsingOptions {
                nodes_limit: XML_NODE_LIMIT,
                ..Default::default()
            },
        )
        .is_ok()
    {
        return "xml";
    }
    "txt"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_documents_from_their_contents() {
        for (value, extension) in [
            (&br#" {"temperature":21} "#[..], "json"),
            (&br#"[1,2]"#[..], "json"),
            (&br#"null"#[..], "json"),
            (&br#"{"x":1} trailing"#[..], "txt"),
            (&b"<root><child /></root>"[..], "xml"),
            (&b"<root><child></root>"[..], "txt"),
            (&b"hello\nworld"[..], "txt"),
            (&b"MZ\0\x80payload"[..], "bin"),
        ] {
            assert_eq!(value_extension(value, false), extension);
        }
    }

    #[test]
    fn opens_a_complete_copy_of_a_value_larger_than_the_preview_limit() {
        let value = format!(r#"{{"value":"{}"}}"#, "x".repeat(2 * 1024 * 1024));
        let mut values = ExternalValues::default();
        let mut opened = None;
        values
            .open(value.as_bytes(), Compression::Auto, |path| {
                assert_eq!(path.file_name().unwrap(), "payload.json");
                assert_eq!(fs::read(path)?, value.as_bytes());
                opened = Some(path.to_owned());
                Ok(())
            })
            .unwrap();
        let path = opened.unwrap();
        assert!(path.exists());
        drop(values);
        assert!(!path.exists());
    }

    #[test]
    fn bounds_the_number_of_temporary_copies() {
        let mut values = ExternalValues::default();
        let mut oldest = None;
        for index in 0..=MAX_TEMP_VALUES {
            values
                .open(b"example", Compression::Original, |path| {
                    if index == 0 {
                        oldest = Some(path.to_owned());
                    }
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(values.recent.len(), MAX_TEMP_VALUES);
        assert!(!oldest.unwrap().exists());
    }

    #[test]
    fn opens_json_validated_during_raw_lz4_detection() {
        let mut values = ExternalValues::default();
        values
            .open(b"\x80{\"x\":1}\0", Compression::Auto, |path| {
                assert_eq!(path.file_name().unwrap(), "payload.json");
                assert_eq!(fs::read(path)?, br#"{"x":1}"#);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn honors_the_value_decoding_mode_and_cleans_up_failed_launches() {
        let gzip = b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x02\x03\xab\x56\xaa\x50\xb2\x32\xac\x05\x00\x5c\x59\xeb\x3b\x07\x00\x00\x00";
        let mut values = ExternalValues::default();
        values
            .open(gzip, Compression::Auto, |path| {
                assert_eq!(path.file_name().unwrap(), "payload.json");
                assert_eq!(fs::read(path)?, br#"{"x":1}"#);
                Ok(())
            })
            .unwrap();
        let mut failed = None;
        let result = values.open(gzip, Compression::Original, |path| {
            assert_eq!(path.file_name().unwrap(), "payload.bin");
            assert_eq!(fs::read(path)?, gzip);
            failed = Some(path.to_owned());
            Err(io::Error::other("no default app"))
        });
        assert!(result.unwrap_err().to_string().contains("default app"));
        assert!(!failed.unwrap().exists());
    }
}
