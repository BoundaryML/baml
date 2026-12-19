import type { FC } from 'react';

export const BAML_TYPE_KEY = '$baml' as const;
export const BAML_TYPE_FIELD = 'type' as const;

export type DisplayMode = 'inline' | 'expanded' | 'auto' | 'inline-hint';

export interface ResultRendererProps {
  value: unknown;
  displayMode?: DisplayMode;
}

export function getBamlType(value: unknown): string | null {
  if (value == null || typeof value !== 'object') return null;
  const baml = (value as Record<string, unknown>)[BAML_TYPE_KEY];
  if (baml == null || typeof baml !== 'object') return null;
  const type = (baml as Record<string, unknown>)[BAML_TYPE_FIELD];
  return typeof type === 'string' ? type : null;
}

const registry = new Map<string, FC<ResultRendererProps>>();

export function registerResultRenderer(
  type: string,
  Component: FC<ResultRendererProps>,
): void {
  registry.set(type, Component);
}

export function getResultRenderer(
  type: string,
): FC<ResultRendererProps> | undefined {
  return registry.get(type);
}

export function getRegisteredResultRenderers(): Map<
  string,
  FC<ResultRendererProps>
> {
  return new Map(registry);
}
