import { BamlStream, BamlHandle, _seedMediaHandle } from '../dist/index.js';
import { _encodeInbound } from '../dist/native.js';

describe('BamlStream', () => {
    test('_toHandle round-trips through the bridge encoder', () => {
        const [key, ht] = _seedMediaHandle();
        const h = new BamlHandle(key, ht);
        const stream = BamlStream._fromHandle<number, string>(h, 'ai.stream.Stream');

        const innerH = stream._toHandle();
        expect(innerH).toBeInstanceOf(BamlHandle);
        expect((stream as unknown as { _classFqn: string })._classFqn).toBe('ai.stream.Stream');

        expect(() => _encodeInbound(stream, 'self')).not.toThrow();
    });
});
