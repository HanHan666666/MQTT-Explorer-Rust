//! Display locale and system time zone are independent of stored timestamps.

use std::{sync::OnceLock, time::SystemTime};

use app_core::config::TimeFormat;
use chrono::{DateTime, FixedOffset, Local, Locale, SecondsFormat, Utc};

pub(super) const TIME_FORMATS: [(TimeFormat, &str); 12] = [
    (TimeFormat::System, "System default"),
    (TimeFormat::English, "en-US"),
    (TimeFormat::EnglishUk, "en-GB"),
    (TimeFormat::Chinese, "zh-CN"),
    (TimeFormat::French, "fr-FR"),
    (TimeFormat::German, "de-DE"),
    (TimeFormat::Japanese, "ja-JP"),
    (TimeFormat::Korean, "ko-KR"),
    (TimeFormat::PortugueseBrazil, "pt-BR"),
    (TimeFormat::Spanish, "es-ES"),
    (TimeFormat::ISO8601, "ISO 8601 (UTC)"),
    (TimeFormat::UtcEpoch, "UTC epoch"),
];

pub(super) fn format_name(format: TimeFormat) -> &'static str {
    TIME_FORMATS
        .iter()
        .find(|(choice, _)| *choice == format)
        .map(|(_, name)| *name)
        .expect("TIME_FORMATS contains every TimeFormat")
}

fn locale_for_tag(tag: &str) -> Locale {
    // Locale data uses POSIX names. Match the browser-style tag first, then
    // fall back to a supported region for its language.
    let mut parts = tag.split(['-', '_']).take_while(|part| part.len() > 1);
    let language = parts.next().unwrap_or_default().to_ascii_lowercase();
    if let Some(region) = parts.find(|part| part.len() == 2) {
        let key = format!("{language}_{}", region.to_ascii_uppercase());
        if let Ok(locale) = Locale::try_from(key.as_str()) {
            return locale;
        }
    }
    match language.as_str() {
        "de" => Locale::de_DE,
        "en" => Locale::en_US,
        "es" => Locale::es_ES,
        "fr" => Locale::fr_FR,
        "ja" => Locale::ja_JP,
        "ko" => Locale::ko_KR,
        "pt" => Locale::pt_PT,
        "zh" if tag.to_ascii_lowercase().contains("hant") => Locale::zh_TW,
        "zh" => Locale::zh_CN,
        _ => Locale::en_US,
    }
}

fn system_locale() -> Locale {
    static LOCALE: OnceLock<Locale> = OnceLock::new();
    *LOCALE.get_or_init(|| {
        sys_locale::get_locale()
            .as_deref()
            .map_or(Locale::en_US, locale_for_tag)
    })
}

pub(super) fn display_time(value: SystemTime, format: TimeFormat) -> String {
    format_time(value, format, false)
}

pub(super) fn display_chart_time(value: SystemTime, format: TimeFormat) -> String {
    format_time(value, format, true)
}

fn format_time(value: SystemTime, format: TimeFormat, time_first: bool) -> String {
    let date: DateTime<Utc> = value.into();
    match format {
        TimeFormat::ISO8601 => date.to_rfc3339_opts(SecondsFormat::Millis, true),
        TimeFormat::UtcEpoch => {
            let millis = date.timestamp_millis();
            let magnitude = millis.unsigned_abs();
            let sign = if millis < 0 { "-" } else { "" };
            format!("{sign}{}.{:03}", magnitude / 1_000, magnitude % 1_000)
        }
        _ => {
            let locale = if format == TimeFormat::System {
                system_locale()
            } else {
                locale_for_tag(format_name(format))
            };
            format_local(
                date.with_timezone(&Local).fixed_offset(),
                locale,
                time_first,
            )
        }
    }
}

fn format_local(date: DateTime<FixedOffset>, locale: Locale, time_first: bool) -> String {
    // Use compact numeric dates for the explicit menu locales. Put the
    // fraction next to seconds, before the AM/PM marker if there is one.
    let (day, clock) = match locale {
        Locale::en_US => ("%m/%d/%Y", "%-I:%M:%S%.3f %p"),
        Locale::en_GB | Locale::fr_FR | Locale::pt_BR | Locale::es_ES => ("%d/%m/%Y", "%T%.3f"),
        Locale::de_DE => ("%d.%m.%Y", "%T%.3f"),
        Locale::zh_CN | Locale::zh_TW | Locale::zh_HK | Locale::ja_JP => ("%Y/%m/%d", "%T%.3f"),
        Locale::ko_KR => ("%Y.%m.%d.", "%p %-I:%M:%S%.3f"),
        _ => ("%x", "%X%.3f"),
    };
    let mut text = String::new();
    let (first, second, separator) = if time_first {
        (clock, day, " · ")
    } else {
        (day, clock, " ")
    };
    if date
        .format_localized(first, locale)
        .write_to(&mut text)
        .is_ok()
        && {
            text.push_str(separator);
            date.format_localized(second, locale)
                .write_to(&mut text)
                .is_ok()
        }
    {
        text.push_str(" UTC");
        text.push_str(&date.offset().to_string());
        return text;
    }
    // Some OS locales supply era or alternate-digit directives Chrono cannot
    // format. Keep the local clock readable without panicking on those directives.
    let fallback = if time_first {
        "%T%.3f · %F UTC%:z"
    } else {
        "%F %T%.3f UTC%:z"
    };
    date.format(fallback).to_string()
}

pub(super) fn chart_tick(value: SystemTime) -> String {
    // Keep chart ticks compact and follow the same clock as the system.
    let date: DateTime<Local> = value.into();
    date.format("%H:%M:%S").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn system_time_matches_the_local_clock_and_explicit_utc_formats_stay_utc() {
        let sample = SystemTime::UNIX_EPOCH + Duration::from_millis(1_767_225_600_123);
        let local: DateTime<Local> = sample.into();
        assert_eq!(chart_tick(sample), local.format("%H:%M:%S").to_string());
        assert!(display_time(sample, TimeFormat::System).ends_with(&local.offset().to_string()));
        assert_eq!(
            display_time(sample, TimeFormat::ISO8601),
            "2026-01-01T00:00:00.123Z"
        );
        assert_eq!(display_time(sample, TimeFormat::UtcEpoch), "1767225600.123");
        let before_epoch = SystemTime::UNIX_EPOCH - Duration::from_millis(250);
        assert_eq!(display_time(before_epoch, TimeFormat::UtcEpoch), "-0.250");
    }

    #[test]
    fn locale_changes_date_order_without_changing_the_timestamp_offset() {
        let date = DateTime::parse_from_rfc3339("2026-01-02T08:09:10.123+08:00").unwrap();
        let us = format_local(date, locale_for_tag("en-US"), false);
        let gb = format_local(date, locale_for_tag("en-GB"), false);
        assert_eq!(us, "01/02/2026 8:09:10.123 AM UTC+08:00");
        assert_eq!(gb, "02/01/2026 08:09:10.123 UTC+08:00");
        assert_eq!(
            format_local(date, locale_for_tag("en-GB"), true),
            "08:09:10.123 · 02/01/2026 UTC+08:00"
        );
        assert_eq!(
            format_local(date, locale_for_tag("zh-CN"), false),
            "2026/01/02 08:09:10.123 UTC+08:00"
        );
        assert_eq!(locale_for_tag("zh-Hant-TW"), Locale::zh_TW);
    }

    #[test]
    fn unsupported_locale_directives_keep_the_local_time_readable() {
        let date = DateTime::parse_from_rfc3339("2026-01-02T08:09:10.123+08:00").unwrap();
        assert_eq!(
            format_local(date, Locale::th_TH, false),
            "2026-01-02 08:09:10.123 UTC+08:00"
        );
    }
}
