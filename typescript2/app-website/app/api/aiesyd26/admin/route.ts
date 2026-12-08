import { type NextRequest, NextResponse } from 'next/server';
import { isAdmin } from '@/lib/aiesyd26-questions';

export const dynamic = 'force-dynamic';

/** Checks the admin password, so the page can say it's wrong before any action fails. */
export async function POST(request: NextRequest) {
  return new NextResponse(null, {
    status: isAdmin(request.headers.get('authorization')) ? 204 : 401,
  });
}
