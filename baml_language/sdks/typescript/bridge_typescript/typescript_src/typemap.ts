import { BamlError } from './errors.js';
import { registerProgramDescriptor } from './native.js';

export type LazyEntry = () => unknown;

export class BamlTypeMap {
    private classLazy = new Map<string, LazyEntry>();
    private enumLazy = new Map<string, LazyEntry>();
    private aliasLazy = new Map<string, LazyEntry>();
    private classCache = new Map<string, unknown>();
    private enumCache = new Map<string, unknown>();
    private aliasCache = new Map<string, unknown>();
    private reverse: Map<unknown, string> | null = null;
    private _descriptor: string | null = null;

    static fromLazyEntries(args: {
        classes: Record<string, LazyEntry>;
        enums: Record<string, LazyEntry>;
        typeAliases: Record<string, LazyEntry>;
        descriptor?: string;
    }): BamlTypeMap {
        const m = new BamlTypeMap();
        for (const [fqn, le] of Object.entries(args.classes)) m.classLazy.set(fqn, le);
        for (const [fqn, le] of Object.entries(args.enums)) m.enumLazy.set(fqn, le);
        for (const [fqn, le] of Object.entries(args.typeAliases)) m.aliasLazy.set(fqn, le);
        m._descriptor = args.descriptor ?? null;
        return m;
    }

    get descriptor(): string | null {
        return this._descriptor;
    }

    private _resolve(
        fqn: string,
        lazy: Map<string, LazyEntry>,
        cache: Map<string, unknown>,
        kind: string,
    ): unknown {
        if (cache.has(fqn)) return cache.get(fqn);
        const thunk = lazy.get(fqn);
        if (thunk === undefined) throw new BamlError(`Unknown ${kind} FQN ${fqn}`);
        let resolved: unknown;
        try {
            resolved = thunk();
        } catch (e) {
            throw new BamlError(`Failed to resolve ${kind} ${fqn}: ${String(e)}`);
        }
        if (resolved === undefined) {
            throw new BamlError(`Could not resolve ${kind} ${fqn} (resolver returned undefined)`);
        }
        cache.set(fqn, resolved);
        return resolved;
    }

    getClass(fqn: string): unknown {
        return this._resolve(fqn, this.classLazy, this.classCache, 'class');
    }

    getEnum(fqn: string): unknown {
        return this._resolve(fqn, this.enumLazy, this.enumCache, 'enum');
    }

    getTypeAlias(fqn: string): unknown {
        return this._resolve(fqn, this.aliasLazy, this.aliasCache, 'type alias');
    }

    private ensureReverse(): void {
        if (this.reverse === null) {
            this.reverse = new Map();
            for (const [fqn, thunk] of this.classLazy) {
                try {
                    this.reverse.set(thunk(), fqn);
                } catch {
                }
            }
            for (const [fqn, thunk] of this.enumLazy) {
                try {
                    this.reverse.set(thunk(), fqn);
                } catch {
                }
            }
        }
    }

    captureType(ctor: unknown): string {
        this.ensureReverse();
        return this.reverse!.get(ctor) ?? '';
    }

    jsTypeToBamlType(ctor: unknown): string {
        this.ensureReverse();
        let cur: unknown = ctor;
        while (cur != null) {
            const fqn = this.reverse!.get(cur);
            if (fqn !== undefined) return fqn;
            cur = Object.getPrototypeOf(cur);
        }
        return '';
    }

    warm(): void {
        for (const k of this.classLazy.keys()) this.getClass(k);
        for (const k of this.enumLazy.keys()) this.getEnum(k);
        for (const k of this.aliasLazy.keys()) this.getTypeAlias(k);
    }
}

let _TYPE_MAP = new BamlTypeMap();
export function setTypeMap(m: BamlTypeMap): void {
    _TYPE_MAP = m;
    registerProgramDescriptor(m.descriptor);
}
export function getTypeMap(): BamlTypeMap {
    return _TYPE_MAP;
}
