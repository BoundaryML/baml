import Link from 'next/link';
import type { ReactNode } from 'react';
import { getEapEvents } from '@/lib/luma';
import { section } from './analytics';
import { BoundaryLogo, BoundaryMark } from './boundary-logo';
import { EarlyAccessBanner } from './early-access-banner';
import { PlatformMenu } from './nav-menu';
import { Socials } from './nav-socials';
import { WRAP } from './ui';

export default async function Nav({
  pinBanner = true,
}: {
  current?: 'blog';
  pinBanner?: boolean;
}) {
  const sessions = (await getEapEvents()).map(
    ({ id, start_at, end_at, timezone }) => ({
      end_at,
      id,
      start_at,
      timezone,
    }),
  );
  const banner = <EarlyAccessBanner sessions={sessions} />;
  return (
    <>
      {!pinBanner && <div {...section('nav')}>{banner}</div>}
      <NavBar>{pinBanner && banner}</NavBar>
    </>
  );
}

function NavBar({ children }: { children: ReactNode }) {
  return (
    <header
      {...section('nav')}
      className="sticky top-0 z-30 border-b border-rule bg-ground"
    >
      {children}
      <nav
        aria-label="Main"
        className={`${WRAP} h-12 sm:h-14 flex items-center justify-between gap-3 sm:gap-6`}
      >
        <div className="flex items-center gap-4 sm:gap-6 lg:gap-10 text-sm">
          <Link
            aria-label="Boundary home"
            className="tap shrink-0 text-white"
            href="/"
          >
            <BoundaryLogo className="hidden h-8 w-auto sm:block" />
            <BoundaryMark className="h-6 w-auto sm:hidden" />
          </Link>
          <div className="flex items-center gap-4 sm:gap-6">
            <PlatformMenu />
            <Link
              className="tap whitespace-nowrap text-body hover:text-ink transition-colors"
              href="/pricing"
            >
              Pricing
            </Link>
            <Link
              className="tap whitespace-nowrap text-body hover:text-ink transition-colors"
              href="/quickstart"
            >
              <span className="hidden min-[360px]:inline sm:hidden md:inline">
                BAML{' '}
              </span>
              Quickstart
            </Link>
          </div>
        </div>

        <div className="hidden min-[400px]:block">
          <Socials
            counts={{ discord: MEMBERS, github: STARS, youtube: SUBSCRIBERS }}
          />
        </div>
      </nav>
    </header>
  );
}

export const STARS = '9.5k';
const MEMBERS = '2.7k';
const SUBSCRIBERS = '9.1k';
