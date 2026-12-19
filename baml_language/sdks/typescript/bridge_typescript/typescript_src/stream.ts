import { BamlHandle } from './native.js';
import { supportsSyncStreamPulls } from './platform.js';
import { invokeTarget } from './proto.js';
import type { InvocationOptions } from './invocation.js';

export class BamlStream<T> {
    private _handle: BamlHandle;
    private _classFqn: string;

    constructor(handle: BamlHandle, classFqn: string) {
        if (classFqn.length === 0) {
            throw new Error('a BAML stream handle must carry its class FQN');
        }
        this._handle = handle;
        this._classFqn = classFqn;
    }

    static _fromHandle<T>(handle: BamlHandle, classFqn: string): BamlStream<T> {
        return new BamlStream<T>(handle, classFqn);
    }

    _toHandle(): BamlHandle {
        return this._handle;
    }

    async next(options?: { $baml?: InvocationOptions | null }): Promise<T> {
        return (await this._callAsync(`${this._classFqn}.next`, options)) as T;
    }
    nextSync(options?: { $baml?: InvocationOptions | null }): T {
        return this._callSync(`${this._classFqn}.next`, options) as T;
    }
    async final(options?: { $baml?: InvocationOptions | null }): Promise<T> {
        return (await this._callAsync(`${this._classFqn}.final`, options)) as T;
    }
    finalSync(options?: { $baml?: InvocationOptions | null }): T {
        return this._callSync(`${this._classFqn}.final`, options) as T;
    }

    private _callSync(fqn: string, options?: { $baml?: InvocationOptions | null }): unknown {
        if (!supportsSyncStreamPulls) {
            throw new Error('synchronous stream pulls are unavailable in Web runtimes; use next() or final() instead');
        }
        return invokeTarget(fqn, { self: this }, options, false);
    }
    private async _callAsync(fqn: string, options?: { $baml?: InvocationOptions | null }): Promise<unknown> {
        return await invokeTarget(fqn, { self: this }, options, true);
    }
}
