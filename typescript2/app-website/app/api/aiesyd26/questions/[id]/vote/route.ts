import { NextResponse } from 'next/server';
import { voteQuestion } from '@/lib/aiesyd26-questions';
import { board, error, redisOr503 } from '../../../_lib/respond';

export const dynamic = 'force-dynamic';

export async function POST(
  _request: Request,
  { params }: { params: Promise<{ id: string }> },
) {
  const redis = redisOr503();
  if (redis instanceof NextResponse) return redis;
  const { id } = await params;
  if (!(await voteQuestion(redis, id))) {
    return error('No such question.', 404);
  }
  return board(redis);
}
