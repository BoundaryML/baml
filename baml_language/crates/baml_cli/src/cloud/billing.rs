//! `baml cloud usage` and `baml cloud billing`.

use std::{
    borrow::Cow,
    io::{self, Write},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context as _, Result};
use bcs_api::cloud::billing::{
    Billing, BillingPlan, Pricing, UpgradeQuote, UpgradeResult, Usage, UsagePrice,
};
use clap::{Args, Subcommand, ValueEnum};
use serde::Serialize;

use super::{
    Cloud, CloudCommand, CloudScope, Detail, Item, bytes, optional, time, time_ms, word, yes_no,
};
use crate::{
    ExitCode,
    output::{
        CommandContext, Outcome, Report, Style,
        layout::{Column, Fields, Table},
    },
    reporter::Reporter,
};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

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
        let end = SystemTime::now();
        let unix_ms = |time: SystemTime| -> Result<i64> {
            let since_epoch = time
                .duration_since(UNIX_EPOCH)
                .context("the system clock is before 1970")?;
            Ok(i64::try_from(since_epoch.as_millis())?)
        };
        let usage = cloud.client.usage(
            &cloud.organization()?.id,
            unix_ms(end - DAY * self.days)?,
            unix_ms(end)?,
        )?;
        Ok(Outcome::ok(UsageReport(usage)))
    }
}

#[derive(Subcommand, Debug)]
pub(crate) enum BillingCommands {
    /// Show the organization's plan and billing status.
    #[command(
        after_long_help = "Examples:\n  Show the selected organization's plan:\n    baml cloud billing get"
    )]
    Get(BillingGetArgs),
    /// Show what each plan charges.
    #[command(
        after_long_help = "Examples:\n  Show the price tiers:\n    baml cloud billing pricing"
    )]
    Pricing(BillingPricingArgs),
    /// Upgrade the organization to the Pro plan.
    #[command(
        after_long_help = "Examples:\n  See what the upgrade costs, and get a quote to confirm:\n    baml cloud billing upgrade --preview\n\n  Confirm a quote, which charges the amount it shows:\n    baml cloud billing upgrade --quote quote_123"
    )]
    Upgrade(BillingUpgradeArgs),
    /// Start a subscription checkout in the browser.
    #[command(
        after_long_help = "Examples:\n  Check out in the browser:\n    baml cloud billing checkout\n\n  Print the checkout URL instead:\n    baml cloud billing checkout --plan pro --no-open"
    )]
    Checkout(BillingCheckoutArgs),
    /// Open the billing portal: invoices, payment methods and cancellation.
    #[command(
        after_long_help = "Examples:\n  Open the billing portal:\n    baml cloud billing portal\n\n  Go straight to cancelling the subscription:\n    baml cloud billing portal --cancel"
    )]
    Portal(BillingPortalArgs),
}

impl BillingCommands {
    pub(crate) fn run(&self, cx: &CommandContext, scope: &CloudScope) -> Result<ExitCode> {
        match self {
            Self::Get(args) => super::run(args, cx, scope),
            Self::Pricing(args) => super::run(args, cx, scope),
            Self::Upgrade(args) => super::run(args, cx, scope),
            Self::Checkout(args) => super::run(args, cx, scope),
            Self::Portal(args) => super::run(args, cx, scope),
        }
    }
}

#[derive(Args, Debug)]
pub(crate) struct BillingGetArgs {}

#[derive(Args, Debug)]
pub(crate) struct BillingPricingArgs {}

#[derive(Args, Debug)]
pub(crate) struct BillingUpgradeArgs {
    /// Quote the upgrade without charging anything.
    #[arg(long, required_unless_present = "quote", conflicts_with = "quote")]
    pub preview: bool,

    /// Confirm the quote a preview returned, charging the amount it showed.
    #[arg(long, value_name = "QUOTE_ID")]
    pub quote: Option<String>,
}

#[derive(ValueEnum, Clone, Copy, Debug)]
pub(crate) enum PlanArg {
    Starter,
    Pro,
}

#[derive(Args, Debug)]
pub(crate) struct BillingCheckoutArgs {
    /// The plan to subscribe to.
    #[arg(long, value_enum)]
    pub plan: Option<PlanArg>,

    /// Print the checkout URL instead of opening a browser.
    #[arg(long)]
    pub no_open: bool,
}

#[derive(Args, Debug)]
pub(crate) struct BillingPortalArgs {
    /// Open the portal on cancelling the subscription.
    #[arg(long)]
    pub cancel: bool,

    /// Print the portal URL instead of opening a browser.
    #[arg(long)]
    pub no_open: bool,
}

impl Item for Billing {
    fn heading(&self) -> String {
        "Billing".to_owned()
    }

    fn fields(&self, style: &Style) -> Vec<(&'static str, String)> {
        let mut fields = vec![
            ("Plan", word(&self.plan)),
            ("Status", optional(style, self.status.as_deref())),
        ];
        if let Some(end) = self.current_period_end {
            let label = if self.cancel_at_period_end {
                "Ends"
            } else {
                "Renews"
            };
            fields.push((label, time(end)));
        }
        fields.push((
            "You can manage billing",
            yes_no(self.has_billing_manage_permission),
        ));
        if let Some(usage) = &self.rolling_usage {
            fields.push(("Spans this period", usage.span_count.to_string()));
            let measuring = if usage.data_volume_complete {
                String::new()
            } else {
                format!(" {}", style.dim("(still being measured)"))
            };
            fields.push((
                "Data this period",
                format!(
                    "{} of {} free{measuring}",
                    count_bytes(usage.data_volume_bytes),
                    count_bytes(usage.free_data_volume_bytes),
                ),
            ));
            let over = if usage.over_free_tier {
                style.bad("yes")
            } else {
                style.good("no")
            };
            fields.push(("Over the free tier", over));
        }
        fields
    }
}

/// What each plan charges.
#[derive(Debug, Serialize)]
#[serde(transparent)]
pub(crate) struct PricingReport(Pricing);

impl Report for PricingReport {
    fn text(&self, out: &mut dyn Write, style: &Style) -> io::Result<()> {
        let pricing = &self.0;
        let mut rows = Vec::new();
        for (plan, charge, price) in [
            ("starter", "base", &pricing.starter.base),
            ("starter", "data volume", &pricing.starter.data_volume),
            ("pro", "base", &pricing.base),
            ("pro", "data volume", &pricing.data_volume),
        ] {
            tiers(style, plan, charge, price, &mut rows);
        }
        Table::new(
            vec![
                Column::text("PLAN"),
                Column::text("CHARGE"),
                Column::number("UP TO"),
                Column::number("PER UNIT"),
                Column::number("FLAT"),
            ],
            rows,
        )
        .heading(format!(
            "{} {}",
            style.accent("Pricing"),
            style.dim(format!(
                "(amounts in the minor unit of {})",
                pricing.currency
            ))
        ))
        .write(out, style)
    }
}

fn tiers(style: &Style, plan: &str, charge: &str, price: &UsagePrice, rows: &mut Vec<Vec<String>>) {
    rows.extend(price.tiers.iter().map(|tier| {
        vec![
            plan.to_owned(),
            charge.to_owned(),
            tier.up_to
                .map_or_else(|| style.dim("no limit"), |limit| limit.to_string()),
            tier.unit_amount_minor.clone(),
            tier.flat_amount_minor.clone(),
        ]
    }));
}

/// An upgrade: the quote a preview returns, or what confirming one did.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub(crate) enum UpgradeReport {
    Quote(UpgradeQuote),
    Confirmed(UpgradeResult),
}

impl Report for UpgradeReport {
    fn text(&self, out: &mut dyn Write, style: &Style) -> io::Result<()> {
        match self {
            Self::Quote(quote) => Fields::new(vec![
                (
                    "Due now".into(),
                    format!(
                        "{} {}",
                        quote.amount_due,
                        style.dim(format!("(minor unit of {})", quote.currency))
                    ),
                ),
                ("Next renewal".into(), time(quote.next_renewal_at)),
                ("Quote".into(), quote.quote_id.clone()),
                ("Quote expires".into(), time(quote.expires_at)),
            ])
            .heading(style.accent("Upgrade to pro"))
            .write(out, style),
            Self::Confirmed(result) => {
                match &result.payment_url {
                    Some(url) if result.payment_required => {
                        writeln!(out, "Payment required: {}", style.url(url))?;
                    }
                    _ => writeln!(out, "{}", style.good("Upgraded to pro."))?,
                }
                if result.review_required {
                    writeln!(out, "Boundary is reviewing the upgrade.")?;
                }
                Ok(())
            }
        }
    }
}

/// A page the user finishes the command on.
#[derive(Debug, Serialize)]
pub(crate) struct Link {
    url: String,
}

impl Report for Link {
    fn text(&self, out: &mut dyn Write, style: &Style) -> io::Result<()> {
        writeln!(out, "{}", style.url(&self.url))
    }
}

impl Link {
    /// Opens `url` in a browser unless `no_open`; the URL is the result either way.
    fn open(url: String, no_open: bool) -> Self {
        if !no_open && webbrowser::open(&url).is_ok() {
            Reporter::new().status("Opened", "your browser to continue");
        }
        Self { url }
    }
}

impl CloudCommand for BillingGetArgs {
    type Output = Detail<Billing>;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        let billing = cloud.client.billing(&cloud.organization()?.id)?;
        Ok(Outcome::ok(Detail(billing)))
    }
}

impl CloudCommand for BillingPricingArgs {
    type Output = PricingReport;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        let pricing = cloud.client.pricing(&cloud.organization()?.id)?;
        Ok(Outcome::ok(PricingReport(pricing)))
    }
}

impl CloudCommand for BillingUpgradeArgs {
    type Output = UpgradeReport;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        let organization = &cloud.organization()?.id;
        let report = match &self.quote {
            Some(quote) => {
                UpgradeReport::Confirmed(cloud.client.confirm_upgrade(organization, quote)?)
            }
            None => UpgradeReport::Quote(cloud.client.preview_upgrade(organization)?),
        };
        Ok(Outcome::ok(report))
    }
}

impl CloudCommand for BillingCheckoutArgs {
    type Output = Link;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        let plan = self.plan.map(|plan| match plan {
            PlanArg::Starter => BillingPlan::Starter,
            PlanArg::Pro => BillingPlan::Pro,
        });
        let url = cloud
            .client
            .start_checkout(&cloud.organization()?.id, plan)?;
        Ok(Outcome::ok(Link::open(url, self.no_open)))
    }
}

impl CloudCommand for BillingPortalArgs {
    type Output = Link;

    fn run(&self, cloud: &Cloud<'_>) -> Result<Outcome<Self::Output>> {
        let url = cloud
            .client
            .start_billing_portal(&cloud.organization()?.id, self.cancel)?;
        Ok(Outcome::ok(Link::open(url, self.no_open)))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::output::text_of;

    fn pricing() -> serde_json::Value {
        let price = json!({"tiers": [
            {"upTo": 1000, "unitAmountMinor": "0", "flatAmountMinor": "0"},
            {"upTo": null, "unitAmountMinor": "0.5", "flatAmountMinor": "0"},
        ]});
        json!({"currency": "usd", "base": price, "dataVolume": price,
            "starter": {"base": price, "dataVolume": price}})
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

    #[test]
    fn pricing_is_one_row_per_tier() {
        let pricing = serde_json::from_value(pricing()).unwrap();
        let text = text_of(&PricingReport(pricing));
        assert!(
            text.starts_with(
                "\
Pricing (amounts in the minor unit of usd)
  PLAN     CHARGE          UP TO  PER UNIT  FLAT
  starter  base             1000         0     0
  starter  base         no limit       0.5     0
"
            ),
            "{text}"
        );
        assert_eq!(text.lines().count(), 10, "{text}");
    }

    #[test]
    fn an_upgrade_is_a_quote_until_it_is_confirmed() {
        let quote: UpgradeQuote = serde_json::from_value(json!({
            "quoteId": "quote_1", "expiresAt": 1_800_000_600, "amountDue": 2000,
            "currency": "usd", "nextRenewalAt": 1_802_563_200, "pricing": pricing(),
        }))
        .unwrap();
        assert_eq!(
            text_of(&UpgradeReport::Quote(quote)),
            "\
Upgrade to pro
  Due now        2000 (minor unit of usd)
  Next renewal   2027-02-14T00:00:00Z
  Quote          quote_1
  Quote expires  2027-01-15T08:10:00Z
"
        );
        let paid: UpgradeResult = serde_json::from_value(
            json!({"paymentRequired": false, "reviewRequired": false, "paymentUrl": null}),
        )
        .unwrap();
        assert_eq!(
            text_of(&UpgradeReport::Confirmed(paid)),
            "Upgraded to pro.\n"
        );
        let unpaid: UpgradeResult = serde_json::from_value(json!({
            "paymentRequired": true, "reviewRequired": false,
            "paymentUrl": "https://pay.example.test/1",
        }))
        .unwrap();
        assert_eq!(
            text_of(&UpgradeReport::Confirmed(unpaid)),
            "Payment required: https://pay.example.test/1\n"
        );
    }
}
