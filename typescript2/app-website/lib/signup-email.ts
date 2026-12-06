import { SIGNUP_EMAIL_MAX } from './signup';

export function isSignupEmail(value: string) {
  return (
    value.length <= SIGNUP_EMAIL_MAX &&
    /^[^\s@<>",;]+@[^\s@<>",;]+\.[^\s@<>",;]+$/.test(value)
  );
}
