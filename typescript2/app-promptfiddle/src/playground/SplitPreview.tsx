// biome-ignore-all lint/style/useFilenamingConvention: Keep the existing public module path.

import { MonacoEditor } from '@b/pkg-editor';
import { configureProxyEnvVar, initPlaygroundEnv } from '@b/pkg-playground';
import { useSetAtom } from 'jotai';
import type { FC } from 'react';
import { useEffect, useMemo } from 'react';
import { blobUrlsAtom, usePlayground } from './PlaygroundProvider';
import { createWorkerBackend } from './worker-backend';

const BOUNDARY_PROXY_URL = 'https://proxy.promptfiddle.com';

configureProxyEnvVar({ url: BOUNDARY_PROXY_URL, visible: true });

export const SplitPreview: FC = () => {
  const { files, setFiles, resetFiles } = usePlayground();
  const setBlobUrls = useSetAtom(blobUrlsAtom);
  const backend = useMemo(
    () =>
      createWorkerBackend({
        onReset: () => {
          resetFiles();
          window.location.reload();
        },
      }),
    [resetFiles],
  );

  useEffect(() => {
    initPlaygroundEnv();
  }, []);

  return (
    <div className="font-vsc text-vsc-text h-full w-full">
      <MonacoEditor
        backend={backend}
        files={files}
        height="100%"
        onBlobUrlsChange={setBlobUrls}
        onFilesChange={setFiles}
      />
    </div>
  );
};
