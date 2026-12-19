export interface BamlErrorDetail {
    value?: unknown;
    bamlTrace?: string[];
    className?: string;
}

export class BamlError extends Error {
    readonly value: unknown;
    readonly bamlTrace: string[];
    readonly className: string | undefined;

    constructor(message: string, detail?: BamlErrorDetail) {
        super(message);
        this.name = 'BamlError';
        this.value = detail?.value;
        this.bamlTrace = detail?.bamlTrace ? [...detail.bamlTrace] : [];
        this.className = detail?.className;
    }
}

export class BamlInvalidArgumentError extends BamlError {
    constructor(message: string, detail?: BamlErrorDetail) {
        super(message, detail);
        this.name = 'BamlInvalidArgumentError';
    }
}

export class BamlClientError extends BamlError {
    constructor(message: string, detail?: BamlErrorDetail) {
        super(message, detail);
        this.name = 'BamlClientError';
    }
}

export class BamlCancelledError extends BamlError {
    constructor(message: string, detail?: BamlErrorDetail) {
        super(message, detail);
        this.name = 'BamlCancelledError';
    }
}

export class BamlAbortError extends Error {
    readonly reason: unknown;

    constructor(message: string, options?: { reason?: unknown }) {
        super(message);
        this.name = 'AbortError';
        this.reason = options?.reason;
    }
}

export class BamlPanic extends BamlError {
    constructor(message: string, detail?: BamlErrorDetail) {
        super(message, detail);
        this.name = 'BamlPanic';
    }
}

export function wrapNativeError(err: unknown): BamlError {
    if (err instanceof BamlError) return err;
    const message = err instanceof Error ? err.message : String(err);
    const code = err !== null && typeof err === 'object' && 'code' in err
        ? (err as { code?: unknown }).code
        : undefined;
    if (code === 'invalid_argument') return new BamlInvalidArgumentError(message);
    return new BamlClientError(message);
}
