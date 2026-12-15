import { describe, expect, it } from 'vitest';
import {
  BAML_LSP_PROTOCOL_MAX,
  BAML_LSP_PROTOCOL_MIN,
  isProtocolCompatible,
} from '../compat';

describe('isProtocolCompatible', () => {
  it('accepts matching protocol versions', () => {
    expect(
      isProtocolCompatible(1, 1, {
        max: BAML_LSP_PROTOCOL_MAX,
        min: BAML_LSP_PROTOCOL_MIN,
      }),
    ).toBe(true);
  });

  it('rejects server protocols outside the client range', () => {
    expect(isProtocolCompatible(2, 1, { max: 1, min: 1 })).toBe(false);
    expect(isProtocolCompatible(1, 2, { max: 1, min: 1 })).toBe(false);
  });
});
