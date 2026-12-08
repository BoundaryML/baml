import { type NextRequest, NextResponse } from 'next/server';
import {
  addQuestion,
  listQuestions,
  MAX_QUESTION_LENGTH,
  parseQuestionText,
} from '@/lib/aiesyd26-questions';
import { board, error, redisOr503 } from '../_lib/respond';

export const dynamic = 'force-dynamic';

export async function GET() {
  const redis = redisOr503();
  if (redis instanceof NextResponse) return redis;
  return NextResponse.json(
    { questions: await listQuestions(redis) },
    {
      // Every open page polls this, so the CDN answers most of them: Redis sees about one read
      // every two seconds however many people are watching.
      headers: {
        'Cache-Control': 'public, s-maxage=2, stale-while-revalidate=5',
      },
    },
  );
}

export async function POST(request: NextRequest) {
  const redis = redisOr503();
  if (redis instanceof NextResponse) return redis;
  const body = await request.json().catch(() => undefined);
  const text = parseQuestionText(body?.text);
  if (!text) {
    return error(`A question is 1 to ${MAX_QUESTION_LENGTH} characters.`, 400);
  }
  if (!(await addQuestion(redis, text))) {
    return error('The board is full.', 409);
  }
  return board(redis, 201);
}
