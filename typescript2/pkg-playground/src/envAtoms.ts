import { useCallback, useEffect, useRef } from 'react';
import { atom, useAtomValue } from 'jotai';
import type { RuntimePort } from './runtime-port';
import {
  defaultSessionStore,
  type EnvVars,
  type EnvVarsUpdate,
  type SessionStoreSnapshot,
  type StringSetUpdate,
} from './session-store';

const sessionSnapshotAtom = atom<SessionStoreSnapshot>(
  defaultSessionStore.getSnapshot(),
);
sessionSnapshotAtom.onMount = (setAtom) =>
  defaultSessionStore.subscribe(setAtom);

export const envVarsAtom = atom(
  (get) => get(sessionSnapshotAtom).envVars,
  (_get, _set, update: EnvVarsUpdate) =>
    defaultSessionStore.setEnvVars(update),
);

export const knownRequiredKeysAtom = atom(
  (get) => get(sessionSnapshotAtom).knownRequiredKeys,
  (_get, _set, update: StringSetUpdate) =>
    defaultSessionStore.setKnownRequiredKeys(update),
);

export const shellEnvVarsAtom = atom(
  (get) => get(sessionSnapshotAtom).shellEnvVars,
);

export const shellOverriddenKeysAtom = atom(
  (get) => get(sessionSnapshotAtom).shellOverriddenKeys,
);

export const shellDeletedKeysAtom = atom(
  (get) => get(sessionSnapshotAtom).shellDeletedKeys,
);

export interface UseEnvVars {
  envVars: Record<string, string>;
  knownRequiredKeys: Set<string>;
  shellEnvVars: Record<string, string>;
  shellOverriddenKeys: Set<string>;
  shellDeletedKeys: Set<string>;
  addEnvVar: (key: string, value: string) => void;
  removeEnvVar: (key: string) => void;
  importEnvVars: (vars: Record<string, string>) => void;
  addRequiredKey: (key: string) => void;
  addShellEnvVar: (key: string, value: string) => void;
  importShellEnvVars: (vars: Record<string, string>) => void;
  revertToShell: (key: string) => void;
}

export function useEnvVars(port: RuntimePort): UseEnvVars {
  const session = useAtomValue(sessionSnapshotAtom);
  const envVars = session.envVars;
  const requiredKeys = session.knownRequiredKeys;
  const shellEnvVars = session.shellEnvVars;
  const shellOverriddenKeys = session.shellOverriddenKeys;
  const shellDeletedKeys = session.shellDeletedKeys;
  const envVarsRef = useRef(envVars);

  useEffect(() => {
    envVarsRef.current = envVars;
  }, [envVars]);

  useEffect(() => {
    return defaultSessionStore.attachRuntimePort(port);
  }, [port]);

  const addEnvVar = useCallback(
    (key: string, value: string) => {
      defaultSessionStore.addEnvVar(key, value);
    },
    [],
  );

  const removeEnvVar = useCallback(
    (key: string) => {
      defaultSessionStore.removeEnvVar(key);
    },
    [],
  );

  const importEnvVars = useCallback(
    (vars: EnvVars) => {
      defaultSessionStore.importEnvVars(vars);
    },
    [],
  );

  const addRequiredKey = useCallback(
    (key: string) => {
      defaultSessionStore.addRequiredKey(key);
    },
    [],
  );

  const addShellEnvVar = useCallback(
    (key: string, value: string) => {
      defaultSessionStore.addShellEnvVar(key, value);
    },
    [],
  );

  const importShellEnvVars = useCallback(
    (vars: EnvVars) => {
      defaultSessionStore.importShellEnvVars(vars);
    },
    [],
  );

  const revertToShell = useCallback(
    (key: string) => {
      defaultSessionStore.revertToShell(key);
    },
    [],
  );

  return {
    envVars,
    knownRequiredKeys: requiredKeys,
    shellEnvVars,
    shellOverriddenKeys,
    shellDeletedKeys,
    addEnvVar,
    removeEnvVar,
    importEnvVars,
    addRequiredKey,
    addShellEnvVar,
    importShellEnvVars,
    revertToShell,
  };
}
