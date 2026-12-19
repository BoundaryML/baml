// biome-ignore-all lint/style/useFilenamingConvention: Keep the existing public module path.
'use client';

import { atom, useAtom } from 'jotai';
import { useCallback, useMemo } from 'react';
import defaultBaml from './default.baml';

type PlaygroundState = {
  files: Record<string, string>;
  setFiles: (files: Record<string, string>) => void;
  resetFiles: () => void;
};

const STORAGE_KEY = 'baml-playground-files';
const MEDIA_STORAGE_KEY = 'baml-playground-media';
const OLD_STORAGE_KEY = 'baml-playground-code';

const DEFAULT_FILES: Record<string, string> = {
  'baml_src/main.baml': defaultBaml,
};

function loadPersistedFiles(): Record<string, string> {
  if (typeof window === 'undefined') return { ...DEFAULT_FILES };

  const result: Record<string, string> = {};

  try {
    const saved = localStorage.getItem(STORAGE_KEY);
    if (saved) {
      const parsed = JSON.parse(saved);
      if (typeof parsed === 'object' && parsed !== null) {
        Object.assign(result, parsed);
      }
    }

    if (Object.keys(result).length === 0) {
      const oldCode = localStorage.getItem(OLD_STORAGE_KEY);
      if (oldCode && oldCode.length > 0) {
        result['baml_src/main.baml'] = oldCode;
        localStorage.removeItem(OLD_STORAGE_KEY);
      }
    }
  } catch {
  }

  try {
    const mediaSaved = localStorage.getItem(MEDIA_STORAGE_KEY);
    if (mediaSaved) {
      const parsed = JSON.parse(mediaSaved);
      if (typeof parsed === 'object' && parsed !== null) {
        Object.assign(result, parsed);
      }
      localStorage.removeItem(MEDIA_STORAGE_KEY);
    }
  } catch {}

  if (Object.keys(result).length === 0) {
    return { ...DEFAULT_FILES };
  }

  return result;
}

export const filesAtom = atom<Record<string, string>>(loadPersistedFiles());

export const blobUrlsAtom = atom<Record<string, string>>({});

export const usePlayground = (): PlaygroundState => {
  const [files, setFilesRaw] = useAtom(filesAtom);

  const setFiles = useCallback(
    (value: Record<string, string>) => {
      setFilesRaw(value);
      try {
        localStorage.setItem(STORAGE_KEY, JSON.stringify(value));
      } catch {
      }
    },
    [setFilesRaw],
  );

  const resetFiles = useCallback(() => {
    const defaults = { ...DEFAULT_FILES };
    setFilesRaw(defaults);
    try {
      localStorage.removeItem(STORAGE_KEY);
      localStorage.removeItem(MEDIA_STORAGE_KEY);
      localStorage.removeItem(OLD_STORAGE_KEY);
    } catch {
    }
  }, [setFilesRaw]);

  return useMemo<PlaygroundState>(
    () => ({ files, resetFiles, setFiles }),
    [files, setFiles, resetFiles],
  );
};
