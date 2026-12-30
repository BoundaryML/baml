import { type NextRequest, NextResponse } from 'next/server';
import { isAdmin } from '@/lib/aiesyd26-questions';

export const dynamic = 'force-dynamic';

export async function POST(request: NextRequest) {
  return new NextResponse(null, {
    status: isAdmin(request.headers.get('authorization')) ? 204 : 401,
  });
}
