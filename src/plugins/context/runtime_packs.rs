//! Generic append-only runtime context packs (PR-13, L1).
//!
//! Covers `working-directory-context` and `time-context` for all models across
//! all platforms. Both are injected strictly into the ephemeral request tail
//! (never into the frozen `system` prompt or `request_prefix`) so KV Cache
//! prefix stability is preserved across turns (INV-DSF4).

use std::path::Path;
use std::time::Duration;

/// Renders the current working directory line in DSH's JSON-escaped form:
/// `Current working directory: "/path/to/project".`
pub(crate) fn working_directory_context(root: &Path) -> String {
    let display = root.to_string_lossy();
    let escaped = serde_json::to_string(display.as_ref())
        .unwrap_or_else(|_| format!("\"{}\"", display.replace('"', "\\\"")));
    format!("Current working directory: {escaped}.")
}

/// Formats a `jiff::Zoned` instant as an ISO-shaped local timestamp with explicit
/// numeric UTC offset and bracketed IANA zone (or fixed offset label when the
/// host timezone has no IANA identifier):
/// `YYYY-MM-DDTHH:MM:SS±HH:MM[Zone]`.
pub(crate) fn format_iso_timestamp(now: &jiff::Zoned) -> String {
    let dt = now.datetime();
    let offset_secs = now.offset().seconds();
    let sign = if offset_secs < 0 { '-' } else { '+' };
    let abs = offset_secs.unsigned_abs();
    let hours = abs / 3600;
    let minutes = (abs % 3600) / 60;
    let zone = now
        .time_zone()
        .iana_name()
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{sign}{:02}:{:02}", abs / 3600, (abs % 3600) / 60));
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{}{:02}:{:02}[{}]",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second(),
        sign,
        hours,
        minutes,
        zone
    )
}

/// Formats a non-negative duration as compact whole-second units (`1d 2h 3m 4s`),
/// mirroring DSH `packages/context/time-context`.
pub(crate) fn format_elapsed_duration(elapsed: Duration) -> String {
    let total_secs = elapsed.as_secs();
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let minutes = (total_secs % 3_600) / 60;
    let seconds = total_secs % 60;
    let mut parts = Vec::with_capacity(4);
    if days > 0 {
        parts.push(format!("{days}d"));
    }
    if hours > 0 {
        parts.push(format!("{hours}h"));
    }
    if minutes > 0 {
        parts.push(format!("{minutes}m"));
    }
    parts.push(format!("{seconds}s"));
    parts.join(" ")
}

/// Renders the append-only time context reading for one instant.
pub(crate) fn time_context_for(now: &jiff::Zoned, elapsed: Option<Duration>) -> String {
    let stamp = format_iso_timestamp(now);
    match elapsed {
        Some(span) => format!(
            "Current local time: {stamp} (elapsed: {}).",
            format_elapsed_duration(span)
        ),
        None => format!("Current local time: {stamp}."),
    }
}

/// Only this segment belongs to the model family. User and extension prompts
/// may quote identical text, so never search/replace across the whole system.
#[derive(Clone)]
pub(crate) struct RouteGuidance {
    service: std::sync::Arc<crate::plugins::deepseek::DeepSeekFamilyService>,
    pub(crate) guidance: Option<&'static str>,
    pub(crate) language: crate::plugins::deepseek::ReminderLanguage,
    base_len: usize,
}

impl RouteGuidance {
    pub(crate) fn new(
        service: std::sync::Arc<crate::plugins::deepseek::DeepSeekFamilyService>,
        config: &crate::ModelConfig,
    ) -> Self {
        Self {
            guidance: service.prompt_guidance(config),
            service,
            language: crate::plugins::deepseek::ReminderLanguage::from_locales(
                sys_locale::get_locales(),
            ),
            base_len: 0,
        }
    }

    pub(crate) fn attach(&mut self, base: &str) -> Option<&'static str> {
        self.base_len = if base.trim().is_empty() {
            0
        } else {
            base.len()
        };
        self.guidance
    }

    pub(crate) fn switch(&mut self, config: &crate::ModelConfig, systems: &mut [&mut String]) {
        let next = self.service.prompt_guidance(config);
        if self.guidance == next {
            return;
        }
        for system in systems {
            let (base, rest) = system.split_at(self.base_len);
            let extra = rest.strip_prefix("\n\n").unwrap_or(rest);
            let suffix = match self.guidance {
                Some(old) => extra.strip_prefix(old).expect("frozen family guidance"),
                None => extra,
            };
            let prefix = crate::plan_mode::compose_workflow_instructions(base.to_owned(), next);
            **system = crate::plan_mode::compose_workflow_instructions(prefix, Some(suffix));
        }
        self.guidance = next;
    }

    pub(crate) fn reminder(&self, now: &jiff::Zoned) -> Option<String> {
        self.guidance?;
        let line = crate::plugins::deepseek::render_reminder_line(now, self.language);
        Some(format!("<latest-reminder>\n{line}\n</latest-reminder>"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn working_directory_context_escapes_paths_like_dsh() {
        let simple = working_directory_context(Path::new("/Users/dev/project"));
        assert_eq!(
            simple,
            r#"Current working directory: "/Users/dev/project"."#
        );

        let spaced = working_directory_context(Path::new(r#"/tmp/my "quoted" dir"#));
        assert_eq!(
            spaced,
            r#"Current working directory: "/tmp/my \"quoted\" dir"."#
        );
    }

    #[test]
    fn time_context_formats_iso_timestamp_with_offset_and_zone() {
        let zoned: jiff::Zoned = "2026-12-24T05:30:45+08:00[Asia/Shanghai]".parse().unwrap();
        assert_eq!(
            format_iso_timestamp(&zoned),
            "2026-12-24T05:30:45+08:00[Asia/Shanghai]"
        );
        assert_eq!(
            time_context_for(&zoned, None),
            "Current local time: 2026-12-24T05:30:45+08:00[Asia/Shanghai]."
        );
        assert_eq!(
            time_context_for(&zoned, Some(Duration::from_secs(3665))),
            "Current local time: 2026-12-24T05:30:45+08:00[Asia/Shanghai] (elapsed: 1h 1m 5s)."
        );
    }

    #[test]
    fn time_context_has_constant_byte_length_across_same_zone_ticks() {
        let t1: jiff::Zoned = "2026-12-24T00:00:01-08:00[America/Los_Angeles]"
            .parse()
            .unwrap();
        let t2: jiff::Zoned = "2026-12-24T23:59:59-08:00[America/Los_Angeles]"
            .parse()
            .unwrap();
        assert_eq!(
            time_context_for(&t1, None).len(),
            time_context_for(&t2, None).len()
        );
    }

    #[test]
    fn fixed_offset_without_a_named_zone_does_not_claim_utc() {
        let now: jiff::Zoned = "2026-12-24T09:00:00+08:00[+08:00]".parse().unwrap();
        let stamp = format_iso_timestamp(&now);
        assert!(stamp.contains("+08:00"));
        assert!(!stamp.contains("[UTC]"));
    }

    #[test]
    fn elapsed_duration_formats_compact_units() {
        assert_eq!(format_elapsed_duration(Duration::from_secs(0)), "0s");
        assert_eq!(format_elapsed_duration(Duration::from_secs(45)), "45s");
        assert_eq!(format_elapsed_duration(Duration::from_secs(125)), "2m 5s");
        assert_eq!(
            format_elapsed_duration(Duration::from_secs(90_061)),
            "1d 1h 1m 1s"
        );
    }
}
