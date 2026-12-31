//! `baml cloud usage`.

use std::{
    borrow::Cow,
    io::{self, Write},
};

use anyhow::Result;
use bcs_api::cloud::billing::Usage;
use clap::{Args, Subcommand};
use serde::Serialize;

use super::{Cloud, CloudCommand, CloudScope, bytes, time_ms};
use crate::{
    ExitCode,
    output::{
        CommandContext, Outcome, Report, Style,
        layout::{Column, Fields, Table},
    },
};

#[derive(Subcommand, Debug)]
pub(crate) enum UsageCommands {
    /// Show how much the organization recorded, day by day.
    #[command(
        after_long_help = "Examples:\n  Show the last 30 days:\n    baml cloud usage get\n\n  Show the last week:\n    baml cloud usage get --days 7"
    )]
    Get(UsageGetArgs),
}

impl UsageCommands {
    pub(crate) fn run(&self, cx: &CommandContext, scope: &CloudScope) -> Result<ExitCode> {
        match self {
            Self::Get(args) => super::run(args, cx, scope),
        }
    }
}

#[derive(Args, Debug)]
pub(crate) struct UsageGetArgs {
    /// How many days back from now to report.
    #[arg(long, value_name = "N", default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..))]
    pub days: u32,
}

/// An organization's usage over a period.
#[derive(Debug, Serialize)]
#[serde(transparent)]
pub(crate) struct UsageReport(Usage);

/// A data volume Boundary may not have measured yet.
fn volume(style: &Style, volume: Option<i64>) -> String {
    volume.map_or_else(|| style.dim("-"), count_bytes)
}

fn count_bytes(volume: i64) -> String {
    bytes(u64::try_from(volume).unwrap_or(0))
}

impl Report for UsageReport {
    fn text(&self, out: &mut dyn Write, style: &Style) -> io::Result<()> {
        let usage = &self.0;
        let mut fields: Vec<(Cow<'static, str>, String)> = vec![
            (
                "Period".into(),
                format!(
                    "{} {} {}",
                    time_ms(usage.start_unix_ms),
                    style.dim("to"),
                    time_ms(usage.end_unix_ms)
                ),
            ),
            ("Spans".into(), usage.span_count.to_string()),
            ("Payloads".into(), usage.payload_count.to_string()),
            ("Data volume".into(), volume(style, usage.data_volume)),
        ];
        if usage.unmeasured_payload_count > 0 {
            fields.push((
                "Measured so far".into(),
                format!(
                    "{} {}",
                    count_bytes(usage.measured_data_volume),
                    style.dim(format!(
                        "({} payload(s) not yet measured)",
                        usage.unmeasured_payload_count
                    ))
                ),
            ));
        }
        Fields::new(fields)
            .heading(style.accent("Usage"))
            .write(out, style)?;
        if usage.daily.is_empty() {
            return Ok(());
        }
        writeln!(out)?;
        let rows = usage
            .daily
            .iter()
            .map(|day| {
                vec![
                    jiff::Timestamp::from_millisecond(day.day_unix_ms).map_or_else(
                        |_| day.day_unix_ms.to_string(),
                        |time| time.to_zoned(jiff::tz::TimeZone::UTC).date().to_string(),
                    ),
                    day.span_count.to_string(),
                    day.payload_count.to_string(),
                    volume(style, day.data_volume),
                ]
            })
            .collect();
        Table::new(
            vec![
                Column::text("DAY"),
                Column::number("SPANS"),
                Column::number("PAYLOADS"),
                Column::number("DATA"),
            ],
            rows,
        )
        .heading(style.accent("By day"))
        .write(out, style)
    }
}

impl CloudCommand for UsageGetArgs {
    type Output = UsageReport;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        let end = jiff::Timestamp::now().as_millisecond();
        let usage = cloud.client.usage(
            &cloud.organization()?.id,
            days_before(end, self.days),
            end,
        )?;
        Ok(Outcome::ok(UsageReport(usage)))
    }
}

/// `days` before `end`, in Unix milliseconds; no further back than 1970.
fn days_before(end: i64, days: u32) -> i64 {
    const DAY_MS: i64 = 24 * 60 * 60 * 1000;
    (end - i64::from(days) * DAY_MS).max(0)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::output::text_of;

    #[test]
    fn more_days_than_since_1970_report_everything() {
        let end = 1_800_057_600_000;
        assert_eq!(days_before(end, 2), 1_799_884_800_000);
        assert_eq!(days_before(end, 30_000), 0);
        assert_eq!(days_before(end, u32::MAX), 0);
    }

    #[test]
    fn usage_is_totals_then_one_row_per_day() {
        let usage = serde_json::from_value(json!({
            "startUnixMs": 1_799_884_800_000_i64, "endUnixMs": 1_800_057_600_000_i64,
            "payloadCount": 7, "spanCount": 40, "dataVolume": null,
            "measuredDataVolume": 900, "unmeasuredPayloadCount": 2,
            "daily": [
                {"dayUnixMs": 1_799_884_800_000_i64, "payloadCount": 5, "spanCount": 30,
                    "dataVolume": 900, "measuredDataVolume": 900, "unmeasuredPayloadCount": 0},
                {"dayUnixMs": 1_799_971_200_000_i64, "payloadCount": 2, "spanCount": 10,
                    "dataVolume": null, "measuredDataVolume": 0, "unmeasuredPayloadCount": 2},
            ],
        }))
        .unwrap();
        assert_eq!(
            text_of(&UsageReport(usage)),
            "\
Usage
  Period           2027-01-14T00:00:00Z to 2027-01-16T00:00:00Z
  Spans            40
  Payloads         7
  Data volume      -
  Measured so far  900 B (2 payload(s) not yet measured)

By day
  DAY         SPANS  PAYLOADS   DATA
  2027-01-14     30         5  900 B
  2027-01-15     10         2      -
"
        );
    }
}
