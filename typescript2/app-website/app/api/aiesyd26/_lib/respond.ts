import type { Redis } from '@upstash/redis';
import { NextResponse } from 'next/server';
import { getRedis, listQuestions } from '@/lib/aiesyd26-questions';

export function error(message: string, status: number) {
  return NextResponse.json({ error: message }, { status });
}

/** The deployment's Redis, or a 503 response when it isn't configured. */
export function redisOr503(): Redis | NextResponse {
  return getRedis() ?? error('The question board is not set up.', 503);
}

/**
 * The current board. Writes answer with it so the writer sees their change at once, without
 * waiting out the shared cache on GET.
 */
export async function board(redis: Redis, status = 200) {
  return NextResponse.json(
    { questions: await listQuestions(redis) },
    { headers: { 'Cache-Control': 'no-store' }, status },
  );
}
