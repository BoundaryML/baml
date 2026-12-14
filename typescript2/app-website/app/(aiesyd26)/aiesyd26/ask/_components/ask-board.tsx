'use client';

import lamb from '@boundaryml/brand/logo/svg/baml-logomark-black.svg';
import Image from 'next/image';
import { useSearchParams } from 'next/navigation';
import {
  type FormEvent,
  useCallback,
  useEffect,
  useRef,
  useState,
} from 'react';
import type { Board, Question } from '@/lib/aiesyd26-questions';

// The server's MAX_QUESTION_LENGTH, which it enforces. Only types can come from that module here,
// because it imports node:crypto.
const MAX_QUESTION_LENGTH = 500;
const API = '/api/aiesyd26/questions';
const POLL_MS = 5000;
const VOTED_KEY = 'aiesyd26:voted';
const ADMIN_KEY = 'aiesyd26:admin';

// Storage can throw (private windows, blocked site data); the board works without it.
function load(storage: () => Storage, key: string): string | null {
  try {
    return storage().getItem(key);
  } catch {
    return null;
  }
}

function save(storage: () => Storage, key: string, value: string | null) {
  try {
    if (value === null) storage().removeItem(key);
    else storage().setItem(key, value);
  } catch {}
}

async function send(
  path: string,
  init: RequestInit,
): Promise<Partial<Board> & { error?: string; status: number }> {
  const res = await fetch(path, { cache: 'no-store', ...init });
  const body = await res.json().catch(() => ({}));
  return { ...body, status: res.status };
}

/** The question form, the ranked list, and, with `?admin`, the moderator controls. */
export default function AskBoard() {
  const wantsAdmin = useSearchParams().has('admin');
  const [questions, setQuestions] = useState<Question[] | undefined>();
  const [text, setText] = useState('');
  const [posting, setPosting] = useState(false);
  const [error, setError] = useState<string | undefined>();
  const [voted, setVoted] = useState<Set<string>>(new Set());
  const [password, setPassword] = useState<string | undefined>();
  const shownRev = useRef(-1);

  useEffect(() => {
    setVoted(new Set(JSON.parse(load(() => localStorage, VOTED_KEY) ?? '[]')));
    setPassword(load(() => sessionStorage, ADMIN_KEY) ?? undefined);
  }, []);

  // The CDN can answer a poll with a copy from before a write this page already shows, so only
  // a board at least as new as the one on screen replaces it.
  const show = useCallback((board: Board) => {
    if (board.rev < shownRev.current) return;
    shownRev.current = board.rev;
    setQuestions(board.questions);
  }, []);

  const refresh = useCallback(async () => {
    const res = await send(API, {}).catch(() => undefined);
    if (res?.questions) show({ questions: res.questions, rev: res.rev ?? 0 });
    else if (res?.error) setError(res.error);
  }, [show]);

  useEffect(() => {
    refresh();
    const timer = setInterval(() => {
      if (!document.hidden) refresh();
    }, POLL_MS);
    const onVisible = () => {
      if (!document.hidden) refresh();
    };
    document.addEventListener('visibilitychange', onVisible);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', onVisible);
    };
  }, [refresh]);

  const isAdmin = wantsAdmin && password !== undefined;
  const auth = { Authorization: `Bearer ${password}` };

  /** Applies a write's response, or shows its error and signs out on a 401. */
  function apply(res: Awaited<ReturnType<typeof send>>) {
    if (res.questions) {
      show({ questions: res.questions, rev: res.rev ?? 0 });
      setError(undefined);
      return true;
    }
    if (res.status === 401) signOut();
    setError(res.error ?? 'Something went wrong. Try again.');
    return false;
  }

  async function ask(e: FormEvent) {
    e.preventDefault();
    if (!text.trim() || posting) return;
    setPosting(true);
    const res = await send(API, {
      body: JSON.stringify({ text }),
      headers: { 'Content-Type': 'application/json' },
      method: 'POST',
    }).catch(() => ({ error: 'Could not reach the board.', status: 0 }));
    if (apply(res)) setText('');
    setPosting(false);
  }

  async function vote(id: string) {
    if (voted.has(id)) return;
    const remember = (ids: Set<string>) => {
      setVoted(ids);
      save(() => localStorage, VOTED_KEY, JSON.stringify([...ids]));
    };
    remember(new Set(voted).add(id));
    const res = await send(`${API}/${id}/vote`, { method: 'POST' }).catch(
      () => ({ error: 'Could not reach the board.', status: 0 }),
    );
    if (!apply(res) && res.status !== 404) {
      const without = new Set(voted);
      without.delete(id);
      remember(without);
    }
  }

  async function setAnswered(id: string, answered: boolean) {
    apply(
      await send(`${API}/${id}`, {
        body: JSON.stringify({ answered }),
        headers: { ...auth, 'Content-Type': 'application/json' },
        method: 'PATCH',
      }),
    );
  }

  async function remove(q: Question) {
    if (!confirm(`Delete "${q.text}"?`)) return;
    apply(await send(`${API}/${q.id}`, { headers: auth, method: 'DELETE' }));
  }

  async function signIn(candidate: string) {
    const res = await fetch('/api/aiesyd26/admin', {
      headers: { Authorization: `Bearer ${candidate}` },
      method: 'POST',
    });
    if (res.status !== 204) {
      setError('Wrong password.');
      return;
    }
    save(() => sessionStorage, ADMIN_KEY, candidate);
    setPassword(candidate);
    setError(undefined);
  }

  function signOut() {
    save(() => sessionStorage, ADMIN_KEY, null);
    setPassword(undefined);
  }

  return (
    <>
      <a className="brand" href="/aiesyd26">
        <Image alt="BAML" src={lamb} />
        <span>Agent workshop</span>
      </a>
      <h1>Ask a question</h1>
      <p className="lede">
        Post a question and upvote the ones you want answered. Following along?
        The guide is at <a href="/aiesyd26">boundaryml.com/aiesyd26</a>.
      </p>

      {wantsAdmin && !isAdmin && <AdminSignIn onSubmit={signIn} />}
      {isAdmin && <AdminPanel count={questions?.length} onSignOut={signOut} />}

      <form onSubmit={ask}>
        <label className="sr-only" htmlFor="question">
          Your question
        </label>
        <textarea
          className="input"
          id="question"
          maxLength={MAX_QUESTION_LENGTH}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) ask(e);
          }}
          placeholder="What do you want to know?"
          value={text}
        />
        <div className="form-row">
          <span className="count">
            {text.length} / {MAX_QUESTION_LENGTH}
          </span>
          <button
            className="btn primary"
            disabled={posting || !text.trim()}
            type="submit"
          >
            {posting ? 'Posting...' : 'Ask'}
          </button>
        </div>
      </form>

      {error && (
        <p className="err" role="alert">
          {error}
        </p>
      )}

      <ol className="qs">
        {questions === undefined && (
          <li className="empty">Loading questions...</li>
        )}
        {questions?.length === 0 && (
          <li className="empty">No questions yet. Ask the first one.</li>
        )}
        {questions?.map((q) => (
          <li className={q.answered ? 'q answered' : 'q'} key={q.id}>
            <button
              aria-label={voted.has(q.id) ? 'Upvoted' : 'Upvote'}
              className={voted.has(q.id) ? 'vote voted' : 'vote'}
              disabled={voted.has(q.id)}
              onClick={() => vote(q.id)}
              type="button"
            >
              <span aria-hidden className="up">
                &#9650;
              </span>
              {q.votes}
            </button>
            <div className="q-body">
              <p className="q-text">{q.text}</p>
              <div className="q-meta">
                {q.answered && <span className="tag">Answered</span>}
                <time dateTime={new Date(q.createdAt).toISOString()}>
                  {new Date(q.createdAt).toLocaleTimeString([], {
                    hour: 'numeric',
                    minute: '2-digit',
                  })}
                </time>
                {isAdmin && (
                  <span className="q-admin">
                    <button
                      className="btn"
                      onClick={() => setAnswered(q.id, !q.answered)}
                      type="button"
                    >
                      {q.answered ? 'Reopen' : 'Mark answered'}
                    </button>
                    <button
                      className="btn"
                      onClick={() => remove(q)}
                      type="button"
                    >
                      Delete
                    </button>
                  </span>
                )}
              </div>
            </div>
          </li>
        ))}
      </ol>
    </>
  );
}

function AdminSignIn({ onSubmit }: { onSubmit: (password: string) => void }) {
  const [value, setValue] = useState('');
  return (
    <form
      className="signin"
      onSubmit={(e) => {
        e.preventDefault();
        if (value) onSubmit(value);
      }}
    >
      <label className="sr-only" htmlFor="admin-password">
        Admin password
      </label>
      <input
        autoComplete="current-password"
        className="input"
        id="admin-password"
        onChange={(e) => setValue(e.target.value)}
        placeholder="Admin password"
        type="password"
        value={value}
      />
      <button className="btn primary" type="submit">
        Sign in
      </button>
    </form>
  );
}

/** The moderator's header: the QR code to put on screen, the count, and sign out. */
function AdminPanel({
  count,
  onSignOut,
}: {
  count: number | undefined;
  onSignOut: () => void;
}) {
  return (
    <section className="panel">
      <Image
        alt="QR code for ba.ml/ask"
        height={240}
        src="/aiesyd26-ask-qr.svg"
        width={240}
      />
      <div>
        <p className="url">ba.ml/ask</p>
        <p>
          Scan to ask a question.
          {count !== undefined &&
            ` ${count} question${count === 1 ? '' : 's'} on the board.`}
        </p>
        <button className="btn" onClick={onSignOut} type="button">
          Sign out
        </button>
      </div>
    </section>
  );
}
