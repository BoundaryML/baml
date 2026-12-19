import '../dist/index.js';
import { _encodeInbound } from '../dist/native.js';

describe('reader bounds', () => {
    test('a sparse array far beyond the node budget is refused at the budget, not materialized', () => {
        const huge = new Array(2 ** 24);
        const started = Date.now();
        expect(() => _encodeInbound(huge, 'self')).toThrow(/more than 1048576 nodes/);
        expect(Date.now() - started).toBeLessThan(10_000);
    });

    test('an array whose length lies through a Proxy is read by what it yields', () => {
        const lying = new Proxy([1, 2, 3], {
            get(target, property, receiver) {
                if (property === 'length') return 1_000_000_000;
                return Reflect.get(target, property, receiver);
            },
        });
        expect(() => _encodeInbound(lying, 'self')).toThrow(/more than 1048576 nodes/);
    });
});
