import { createRequire } from 'node:module';
import { existsSync } from 'node:fs';
import { isAbsolute } from 'node:path';

const VARIABLE = 'BAML_BRIDGE_PATH';

export function applyBridgePathOverride(env: NodeJS.ProcessEnv = process.env): void {
    const configured = env[VARIABLE];
    if (configured === undefined || configured === '') {
        return;
    }
    if (!isAbsolute(configured)) {
        throw new Error(`${VARIABLE} must be an absolute native-library file path; received ${configured}.`);
    }
    if (!existsSync(configured)) {
        throw new Error(`${VARIABLE} file does not exist: ${configured}.`);
    }
    try {
        createRequire(import.meta.url)(configured);
    } catch (cause) {
        throw new Error(
            `Failed to load the exact ${VARIABLE} file ${configured}; packaged fallback is disabled.`,
            { cause },
        );
    }
    env.NAPI_RS_NATIVE_LIBRARY_PATH = configured;
}

applyBridgePathOverride();
