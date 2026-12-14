// CONTENT PARITY: keep substantive copy in sync with content/pricing.md.
import { SiAmazonwebservices, SiGooglecloud } from 'react-icons/si';
import { VscAzure } from 'react-icons/vsc';
import { section } from '@/components/home/analytics';
import { SIGNUP } from '@/components/home/links';
import { PAGE_WRAP, PageShell } from '@/components/home/page-shell';
import { Button, LINKS } from '@/components/home/ui';
import { Meter } from '@/components/pricing/meter';
import { SoftwareApplicationStructuredData } from '@/components/structured-data';
import { CLOUD_EARLY_ACCESS_DATA } from '@/lib/cloud-plans';

export default function PricingPage() {
  return (
    <PageShell>
      <SoftwareApplicationStructuredData />
      <section
        {...section('pricing_header')}
        className={`${PAGE_WRAP} py-14 md:py-20`}
      >
        <div className="text-center">
          <h1 className="v4-h1">BAML is free and open source.</h1>
          <p className="mx-auto mt-5 max-w-[38rem] v4-body text-ink-2">
            Build, test, and ship with the BAML toolchain. Use production data
            in Boundary Cloud to guide your next change.
          </p>
        </div>

        <div className="mx-auto mt-10 max-w-[840px]">
          <div className="flex flex-wrap items-center justify-between gap-5 rounded-xl border border-rule bg-raised p-6">
            <div className="max-w-lg">
              <h2 className="v4-h3 text-head">BAML toolchain</h2>
              <p className="mt-2 text-sm text-ink-2">
                Install the language, compiler, and developer tools. Run tests,
                generate typed SDKs, and inspect traces locally without an
                account.
              </p>
            </div>
            <Button href={LINKS.quickstart} variant="secondary">
              Install BAML
            </Button>
          </div>

          <h2 className="mt-10 v4-h3 text-head">Boundary Cloud</h2>
          <p className="mt-2 max-w-[42rem] v4-body text-ink-2">
            Hyperobservability for BAML. Explore production traces and profiles
            with SQL or <code>baml query</code>, and use dashboards and alerts
            to track what matters to your team.
          </p>
          <div className="mt-4 rounded-xl border border-clover/60 bg-clover/[0.07] p-6">
            <div className="flex flex-wrap items-end justify-between gap-5">
              <div>
                <h3 className="text-lg font-semibold text-head">
                  Hosted Cloud free tier
                </h3>
                <p className="mt-3 font-display text-3xl font-medium leading-tight text-head">
                  {CLOUD_EARLY_ACCESS_DATA}{' '}
                  <span className="font-sans text-sm font-normal text-ink-2">
                    per month
                  </span>
                </p>
                <p className="mt-1 text-sm text-ink-2">
                  Captured data included.{' '}
                  <a
                    className="whitespace-nowrap text-accent underline underline-offset-4"
                    href="#billing"
                  >
                    What counts?
                  </a>
                </p>
              </div>
              <div>
                <p className="mb-3 text-sm text-ink-2">
                  No credit card required.
                </p>
                <Button href={SIGNUP}>Get started with the free tier</Button>
              </div>
            </div>
            <ul className="mt-5 list-disc space-y-1.5 border-t border-rule pt-4 pl-5 text-sm text-ink-2 marker:text-accent">
              <li>Unlimited spans and profiles</li>
              <li>SQL queries, dashboards, and alerts</li>
              <li>Unlimited members, projects, and environments</li>
            </ul>
          </div>
          <div className="mt-4 flex flex-wrap items-center justify-between gap-5 rounded-xl border border-rule bg-raised p-6">
            <div className="max-w-lg">
              <h3 className="text-lg font-medium text-head">
                Bring Your Own Cloud (BYOC)
              </h3>
              <p className="mt-2 text-sm leading-relaxed text-ink-2">
                Deploy Boundary Cloud in your own cloud environment.
              </p>
              <ul
                aria-label="Cloud providers"
                className="mt-4 flex flex-wrap items-center gap-x-5 gap-y-3 text-sm text-ink-2"
              >
                <li className="flex items-center gap-2">
                  <SiAmazonwebservices
                    aria-hidden="true"
                    className="size-6 text-head"
                  />
                  AWS
                </li>
                <li className="flex items-center gap-2">
                  <SiGooglecloud
                    aria-hidden="true"
                    className="size-6 text-head"
                  />
                  Google Cloud
                </li>
                <li className="flex items-center gap-2">
                  <VscAzure aria-hidden="true" className="size-6 text-head" />
                  Microsoft Azure
                </li>
              </ul>
            </div>
            <Button href={SIGNUP} variant="secondary">
              Request early access
            </Button>
          </div>

          <section
            aria-labelledby="data-allowance"
            className="mt-12 scroll-mt-28 border-t border-rule pt-8"
            id="billing"
          >
            <h2 className="v4-h3 text-head" id="data-allowance">
              What counts toward the data allowance?
            </h2>
            <p className="mt-2 max-w-[40rem] text-sm leading-relaxed text-ink-2">
              For a function call, the captured inputs and outputs count toward
              your allowance. You can still see when the call started and how
              long it took without using that allowance.
            </p>
            <div className="mt-5">
              <Meter />
            </div>
            <div className="mt-4 grid gap-4 sm:grid-cols-2">
              <div className="rounded-xl border border-rule bg-raised p-5">
                <h3 className="font-medium text-head">
                  Counts toward the allowance
                </h3>
                <ul className="mt-3 list-disc space-y-1.5 pl-5 text-sm text-ink-2">
                  <li>Captured function inputs and outputs</li>
                  <li>Log messages and captured process context</li>
                  <li>Captured network request and response data</li>
                </ul>
              </div>
              <div className="rounded-xl border border-rule bg-raised p-5">
                <h3 className="font-medium text-head">Included separately</h3>
                <ul className="mt-3 list-disc space-y-1.5 pl-5 text-sm text-ink-2">
                  <li>Spans and their timings</li>
                  <li>Profiles</li>
                </ul>
              </div>
            </div>
          </section>
        </div>
      </section>
    </PageShell>
  );
}
