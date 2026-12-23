import { type NextRequest, NextResponse } from 'next/server';
import { deleteQuestion, isAdmin, setAnswered } from '@/lib/aiesyd26-questions';
import { board, error, redisOr503 } from '../../_lib/respond';

export const dynamic = 'force-dynamic';

type Context = { params: Promise<{ id: string }> };

/** Marks a question answered or open again. Admin only. */
export async function PATCH(request: NextRequest, { params }: Context) {
  if (!isAdmin(request.headers.get('authorization'))) {
    return error('Unauthorized', 401);
  }
  const redis = redisOr503();
  if (redis instanceof NextResponse) return redis;
  const body = await request.json().catch(() => undefined);
  if (typeof body?.answered !== 'boolean') {
    return error('Send { "answered": true } or { "answered": false }.', 400);
  }
  const { id } = await params;
  if (!(await setAnswered(redis, id, body.answered))) {
    return error('No such question.', 404);
  }
  return board(redis);
}

/** Deletes a question. Admin only. */
export async function DELETE(request: NextRequest, { params }: Context) {
  if (!isAdmin(request.headers.get('authorization'))) {
    return error('Unauthorized', 401);
  }
  const redis = redisOr503();
  if (redis instanceof NextResponse) return redis;
  const { id } = await params;
  if (!(await deleteQuestion(redis, id))) {
    return error('No such question.', 404);
  }
  return board(redis);
}
