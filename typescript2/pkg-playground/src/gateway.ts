import { defaultSessionStore, type SessionStore } from './session-store';
import { BOUNDARY_PROXY_URL_KEY, getProxyEnvVarConfig } from './proxy-config';

const DEFAULT_ENV_VARS: Record<string, string> = {
  OPENAI_API_KEY: 'placeholder',
  ANTHROPIC_API_KEY: 'placeholder',
  AI_GATEWAY_API_KEY: 'placeholder',
};
const DEFAULTS_SEEDED_STORAGE_KEY = 'baml-playground-defaults-seeded-v2';

let store: SessionStore = defaultSessionStore;

function defaultsAlreadySeeded(): boolean {
  if (typeof window === 'undefined') return true;
  try {
    return window.localStorage.getItem(DEFAULTS_SEEDED_STORAGE_KEY) === 'true';
  } catch {
    return false;
  }
}

function markDefaultsSeeded(): void {
  if (typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(DEFAULTS_SEEDED_STORAGE_KEY, 'true');
  } catch {
  }
}

export function initPlaygroundEnv(s: SessionStore = defaultSessionStore): void {
  store = s;
  if (defaultsAlreadySeeded()) return;
  const proxyUrl = getProxyEnvVarConfig().url;
  s.setEnvVars((prev) => ({
    ...DEFAULT_ENV_VARS,
    ...(proxyUrl ? { [BOUNDARY_PROXY_URL_KEY]: proxyUrl } : {}),
    ...prev,
  }));
  markDefaultsSeeded();
}

export function setGatewayEnabled(enabled: boolean): void {
  if (enabled) {
    const proxyUrl = getProxyEnvVarConfig().url;
    store.setEnvVars((prev) => ({ ...prev, [BOUNDARY_PROXY_URL_KEY]: proxyUrl }));
  } else {
    store.setEnvVars((prev) => {
      const { [BOUNDARY_PROXY_URL_KEY]: _omit, ...rest } = prev;
      return rest;
    });
  }
}
