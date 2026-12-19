'use client';

import { useEffect } from 'react';

export default function ForceDark() {
  useEffect(() => {
    const root = document.documentElement;
    const previous = root.dataset.theme;
    root.dataset.theme = 'dark';
    return () => {
      if (previous) root.dataset.theme = previous;
    };
  }, []);
  return null;
}
