import { createHash, randomUUID, timingSafeEqual } from 'node:crypto';
import { Redis } from '@upstash/redis';

// The question board for the AI Engineer Sydney 2026 workshop (/aiesyd26/ask), stored in Upstash
// Redis. A question's text never changes after it is posted, so it lives apart from the two things
// that do (its votes and whether it was answered); concurrent votes and admin edits then never
// overwrite each other.

export const MAX_QUESTION_LENGTH = 500;
export const MAX_QUESTIONS = 1000;

export const KEYS = {
  answered: 'aiesyd26:answered',
  questions: 'aiesyd26:questions',
  rev: 'aiesyd26:rev',
  votes: 'aiesyd26:votes',
} as const;

export interface Board {
  questions: Question[];
  rev: number;
}

export interface Question {
  id: string;
  text: string;
  createdAt: number;
  votes: number;
  answered: boolean;
}

interface StoredQuestion {
  text: string;
  createdAt: number;
}

let client: Redis | undefined;

export function getRedis(): Redis | undefined {
  const url = process.env.KV_REST_API_URL ?? process.env.UPSTASH_REDIS_REST_URL;
  const token =
    process.env.KV_REST_API_TOKEN ?? process.env.UPSTASH_REDIS_REST_TOKEN;
  if (!url || !token) return undefined;
  client ??= new Redis({ token, url });
  return client;
}

export function isAdmin(
  authorization: string | null,
  password: string | undefined = process.env.AIESYD26_ADMIN_PASSWORD,
): boolean {
  if (!password || !authorization?.startsWith('Bearer ')) return false;
  // Hashing both sides gives equal-length buffers, which timingSafeEqual needs.
  const digest = (s: string) => createHash('sha256').update(s).digest();
  return timingSafeEqual(
    digest(authorization.slice('Bearer '.length)),
    digest(password),
  );
}

export function parseQuestionText(input: unknown): string | undefined {
  if (typeof input !== 'string') return undefined;
  const text = input.trim();
  if (text.length === 0 || text.length > MAX_QUESTION_LENGTH) return undefined;
  return text;
}

export function sortQuestions(questions: Question[]): Question[] {
  return [...questions].sort(
    (a, b) =>
      Number(a.answered) - Number(b.answered) ||
      b.votes - a.votes ||
      a.createdAt - b.createdAt,
  );
}

// A transaction rather than a pipeline, so the revision matches the questions it is read with.
export async function readBoard(redis: Redis): Promise<Board> {
  const [stored, votes, answered, rev] = await redis
    .multi()
    .hgetall<Record<string, StoredQuestion>>(KEYS.questions)
    .hgetall<Record<string, number>>(KEYS.votes)
    .smembers<string[]>(KEYS.answered)
    .get<number>(KEYS.rev)
    .exec<
      [
        Record<string, StoredQuestion> | null,
        Record<string, number> | null,
        string[],
        number | null,
      ]
    >();
  const answeredIds = new Set(answered.map(String));
  return {
    questions: sortQuestions(
      Object.entries(stored ?? {}).map(([id, q]) => ({
        answered: answeredIds.has(id),
        createdAt: q.createdAt,
        id,
        text: q.text,
        votes: Number(votes?.[id] ?? 0),
      })),
    ),
    rev: Number(rev ?? 0),
  };
}

// The check and the write run in one script so the cap holds under concurrent posts.
const ADD = `
if redis.call('HLEN', KEYS[1]) >= tonumber(ARGV[1]) then return 0 end
redis.call('HSET', KEYS[1], ARGV[2], ARGV[3])
redis.call('INCR', KEYS[2])
return 1
`;

export async function addQuestion(
  redis: Redis,
  text: string,
  now: number = Date.now(),
): Promise<string | undefined> {
  const id = randomUUID();
  const stored: StoredQuestion = { createdAt: now, text };
  const added = await redis.eval<string[], number>(
    ADD,
    [KEYS.questions, KEYS.rev],
    [String(MAX_QUESTIONS), id, JSON.stringify(stored)],
  );
  return added === 1 ? id : undefined;
}

// Checking that the question exists in the same script keeps a vote racing a delete from leaving
// an orphaned count behind.
const VOTE = `
if redis.call('HEXISTS', KEYS[1], ARGV[1]) == 0 then return 0 end
redis.call('HINCRBY', KEYS[2], ARGV[1], 1)
redis.call('INCR', KEYS[3])
return 1
`;

export async function voteQuestion(redis: Redis, id: string): Promise<boolean> {
  const voted = await redis.eval<string[], number>(
    VOTE,
    [KEYS.questions, KEYS.votes, KEYS.rev],
    [id],
  );
  return voted === 1;
}

const SET_ANSWERED = `
if redis.call('HEXISTS', KEYS[1], ARGV[1]) == 0 then return 0 end
if ARGV[2] == '1' then
  redis.call('SADD', KEYS[2], ARGV[1])
else
  redis.call('SREM', KEYS[2], ARGV[1])
end
redis.call('INCR', KEYS[3])
return 1
`;

export async function setAnswered(
  redis: Redis,
  id: string,
  answered: boolean,
): Promise<boolean> {
  const set = await redis.eval<string[], number>(
    SET_ANSWERED,
    [KEYS.questions, KEYS.answered, KEYS.rev],
    [id, answered ? '1' : '0'],
  );
  return set === 1;
}

const DELETE = `
if redis.call('HDEL', KEYS[1], ARGV[1]) == 0 then return 0 end
redis.call('HDEL', KEYS[2], ARGV[1])
redis.call('SREM', KEYS[3], ARGV[1])
redis.call('INCR', KEYS[4])
return 1
`;

export async function deleteQuestion(
  redis: Redis,
  id: string,
): Promise<boolean> {
  const removed = await redis.eval<string[], number>(
    DELETE,
    [KEYS.questions, KEYS.votes, KEYS.answered, KEYS.rev],
    [id],
  );
  return removed === 1;
}
