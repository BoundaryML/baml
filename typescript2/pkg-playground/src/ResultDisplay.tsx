import type { FC } from 'react';
import type { BamlJsValue } from '@b/pkg-proto';
import type { ResultRendererProps } from './result-renderers';
import { ValueRenderer } from './ValueRenderer';

export interface ResultDisplayProps {
  result: BamlJsValue;
  customRenderers?: Record<string, FC<ResultRendererProps>>;
}

export const ResultDisplay: FC<ResultDisplayProps> = ({
  result,
  customRenderers,
}) => {
  return (
    <ValueRenderer
      value={result}
      customRenderers={customRenderers}
      displayMode="expanded"
    />
  );
};
