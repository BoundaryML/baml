import assert from 'node:assert/strict';
import { describe, test } from 'node:test';
import { Redis } from '@upstash/redis';
import {
  addQuestion,
  deleteQuestion,
  isAdmin,
  KEYS,
  MAX_QUESTION_LENGTH,
  MAX_QUESTIONS,
  parseQuestionText,
  readBoard,
  setAnswered,
  sortQuestions,
  voteQuestion,
} from '../lib/aiesyd26-questions.ts';

describe('isAdmin', () => {
  test('accepts the password as a bearer token', () => {
    assert.equal(isAdmin('Bearer hunter2', 'hunter2'), true);
  });

  test('rejects a wrong, missing, or differently sized token', () => {
    assert.equal(isAdmin('Bearer hunter3', 'hunter2'), false);
    assert.equal(isAdmin('Bearer hunter22', 'hunter2'), false);
    assert.equal(isAdmin('Bearer ', 'hunter2'), false);
    assert.equal(isAdmin(null, 'hunter2'), false);
    assert.equal(isAdmin('hunter2', 'hunter2'), false);
  });

  test('rejects everything when no password is configured', () => {
    assert.equal(isAdmin('Bearer ', undefined), false);
    assert.equal(isAdmin('Bearer ', ''), false);
  });
});

describe('parseQuestionText', () => {
  test('trims the text', () => {
    assert.equal(parseQuestionText('  why BAML?  \n'), 'why BAML?');
  });

  test('rejects empty, whitespace-only, and non-string input', () => {
    assert.equal(parseQuestionText(''), undefined);
    assert.equal(parseQuestionText(' \n\t '), undefined);
    assert.equal(parseQuestionText(42), undefined);
    assert.equal(parseQuestionText(undefined), undefined);
  });

  test('allows exactly the maximum length and no more', () => {
    const max = 'a'.repeat(MAX_QUESTION_LENGTH);
    assert.equal(parseQuestionText(max), max);
    assert.equal(parseQuestionText(`${max}a`), undefined);
  });
});

describe('sortQuestions', () => {
  const q = (id, votes, createdAt, answered = false) => ({
    answered,
    createdAt,
    id,
    text: id,
    votes,
  });

  test('puts open questions first, then most votes, then oldest', () => {
    const sorted = sortQuestions([
      q('answered-popular', 9, 1, true),
      q('new-tied', 2, 30),
      q('old-tied', 2, 10),
      q('top', 5, 20),
      q('unvoted', 0, 5),
    ]);
    assert.deepEqual(
      sorted.map((x) => x.id),
      ['top', 'old-tied', 'new-tied', 'unvoted', 'answered-popular'],
    );
  });
});

// Round trips through a real Redis. Set AIESYD26_TEST_REDIS_URL and AIESYD26_TEST_REDIS_TOKEN to
// an Upstash-compatible endpoint, such as serverless-redis-http in front of a local Redis. The
// tests clear the board's keys, so never point them at the production database.
const url = process.env.AIESYD26_TEST_REDIS_URL;
const token = process.env.AIESYD26_TEST_REDIS_TOKEN;

describe('the board in Redis', { skip: !url && 'no test Redis' }, () => {
  const redis = url ? new Redis({ token, url }) : undefined;
  const reset = () =>
    redis.del(KEYS.questions, KEYS.votes, KEYS.answered, KEYS.rev);
  const list = async () => (await readBoard(redis)).questions;
  const rev = async () => (await readBoard(redis)).rev;

  test('an empty board lists nothing', async () => {
    await reset();
    assert.deepEqual(await readBoard(redis), { questions: [], rev: 0 });
  });

  test('every write moves the revision forward', async () => {
    await reset();
    const seen = [await rev()];
    const id = await addQuestion(redis, 'a');
    seen.push(await rev());
    await voteQuestion(redis, id);
    seen.push(await rev());
    await setAnswered(redis, id, true);
    seen.push(await rev());
    await deleteQuestion(redis, id);
    seen.push(await rev());
    assert.deepEqual(seen, [0, 1, 2, 3, 4]);
  });

  test('stores text verbatim, including text that is itself JSON', async () => {
    await reset();
    const texts = ['what is "SAP"?', '{"a": 1}', '42', 'null', 'emoji? 🐑'];
    for (const text of texts) await addQuestion(redis, text);
    const listed = (await list()).map((x) => x.text).sort();
    assert.deepEqual(listed, [...texts].sort());
  });

  test('votes, answers and deletes', async () => {
    await reset();
    const a = await addQuestion(redis, 'a', 1);
    const b = await addQuestion(redis, 'b', 2);

    assert.equal(await voteQuestion(redis, b), true);
    assert.equal(await voteQuestion(redis, b), true);
    let listed = await list();
    assert.deepEqual(
      listed.map((x) => [x.id, x.votes, x.answered]),
      [
        [b, 2, false],
        [a, 0, false],
      ],
    );

    assert.equal(await setAnswered(redis, b, true), true);
    listed = await list();
    assert.deepEqual(
      listed.map((x) => [x.id, x.answered]),
      [
        [a, false],
        [b, true],
      ],
    );
    assert.equal(await setAnswered(redis, b, false), true);
    assert.equal((await list())[0].answered, false);

    assert.equal(await deleteQuestion(redis, b), true);
    assert.deepEqual(
      (await list()).map((x) => x.id),
      [a],
    );
    assert.equal(await redis.hexists(KEYS.votes, b), 0);
  });

  test('a missing question cannot be voted, answered, or deleted', async () => {
    await reset();
    assert.equal(await voteQuestion(redis, 'nope'), false);
    assert.equal(await setAnswered(redis, 'nope', true), false);
    assert.equal(await deleteQuestion(redis, 'nope'), false);
    assert.equal(await redis.exists(KEYS.votes, KEYS.answered), 0);
    assert.equal(await rev(), 0);
  });

  test('stops accepting questions once the board is full', async () => {
    await reset();
    const filler = Object.fromEntries(
      Array.from({ length: MAX_QUESTIONS }, (_, i) => [
        `filler-${i}`,
        JSON.stringify({ createdAt: i, text: 'x' }),
      ]),
    );
    await redis.hset(KEYS.questions, filler);
    assert.equal(await addQuestion(redis, 'one too many'), undefined);
    assert.equal(await rev(), 0);
    assert.equal(await redis.hlen(KEYS.questions), MAX_QUESTIONS);
    await reset();
  });
});
