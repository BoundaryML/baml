import { mintHostValueKey, registerHostValueReleaseCallback, releaseHostValueKey, BamlHandle, type HandleKey } from './native.js';
import { baml_bridge } from './proto/baml_cffi.js';

const BamlHandleType = baml_bridge.cffi.v1.BamlHandleType;

const hostValueMap = new Map<bigint, unknown>();

function handleKeyToBigint(key: HandleKey): bigint {
    const low = BigInt(key.low >>> 0);
    const high = BigInt(key.high >>> 0);
    return (high << 32n) | low;
}

export function registerHostOpaque(value: unknown): HandleKey {
    const key = mintHostValueKey();
    hostValueMap.set(handleKeyToBigint(key), value);
    return key;
}

export function releaseHostOpaque(key: HandleKey): void {
    releaseHostValueKey(key);
}

export function lookupHostValue(key: bigint): unknown {
    return hostValueMap.get(key);
}

export function tryRehydrateHostValueByKey(handle: unknown): unknown {
    if (!(handle instanceof BamlHandle)) return undefined;
    if (handle.handleType !== BamlHandleType.HOST_VALUE_OPAQUE) return undefined;
    return lookupHostValue(handleKeyToBigint(handle.key));
}

function _releaseHostValue(key: HandleKey): void {
    hostValueMap.delete(handleKeyToBigint(key));
}

registerHostValueReleaseCallback(_releaseHostValue);
