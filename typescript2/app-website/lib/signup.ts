export const SIGNUP_TYPES = [
  {
    description: 'Share your details to join the early access list.',
    heading: 'Request access',
    id: 'free',
    label: 'Free Cloud early access',
  },
  {
    description:
      'Join an optional walkthrough of how code, tests, and production traces fit together.',
    heading: 'Live onboarding',
    id: 'onboarding',
    label: 'Weekly live onboarding',
  },
] as const;

export type SignupType = (typeof SIGNUP_TYPES)[number]['id'];

export const PROJECT_STAGES = [
  ['exploring', 'Haven’t started'],
  ['prototype', 'Prototyping'],
  ['beta', 'Beta testing'],
  ['production', 'In production'],
] as const;

export const SIGNUP_EMAIL_MAX = 254;

const JOIN_WINDOW_MS = 15 * 60 * 1000;

export function sessionTiming(
  session: { start_at: string; end_at: string },
  now: number,
) {
  const starts = Date.parse(session.start_at);
  const ends = Date.parse(session.end_at);
  if (now >= ends) return 'ended';
  if (now >= starts) return 'live';
  if (starts - now <= JOIN_WINDOW_MS) return 'soon';
  return 'upcoming';
}
export const SIGNUP_COMPANY_MAX = 120;
export const SIGNUP_OTHER_LANGUAGES_MAX = 200;
export const SIGNUP_PROJECT_MAX = 600;

export const SIGNUP_NAME_MAX = 120;
export const SIGNUP_LANGUAGES = [
  'Python',
  'TypeScript',
  'JavaScript',
  'Go',
  'Rust',
  'Java',
  'C#',
  'C++',
  'Ruby',
  'PHP',
  'BAML',
  'Other',
] as const;

export const SIGNUP_TOOLS = [
  'Datadog',
  'Sentry',
  'Grafana',
  'LangSmith',
  'Langfuse',
  'Arize Phoenix',
  'Other',
] as const;
