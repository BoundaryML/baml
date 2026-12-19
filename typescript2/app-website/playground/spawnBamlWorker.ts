export function createRawBamlWorker(): Worker {
  return new Worker(new URL('./baml-worker.ts', import.meta.url), {
    type: 'module',
    name: 'BAML Editor Worker',
  });
}

export function createInitializedBamlWorker(
  initialCode: string,
): Promise<Worker> {
  return new Promise<Worker>((resolve, reject) => {
    let worker: Worker;
    try {
      worker = createRawBamlWorker();
    } catch (err) {
      reject(err instanceof Error ? err : new Error(String(err)));
      return;
    }

    const onReady = (event: MessageEvent) => {
      if (event.data?.type !== 'ready') return;
      worker.removeEventListener('message', onReady);
      resolve(worker);
    };
    worker.addEventListener('message', onReady);

    worker.postMessage({
      type: 'init',
      initialFiles: { 'baml_src/main.baml': initialCode },
      rootPath: '/workspace',
    });
  });
}

let readyPromise: Promise<Worker> | null = null;

export function getBamlWorker(initialCode: string): Promise<Worker> {
  if (readyPromise) return readyPromise;

  readyPromise = new Promise<Worker>((resolve, reject) => {
    let worker: Worker;
    try {
      worker = new Worker(new URL('./baml-worker.ts', import.meta.url), {
        type: 'module',
        name: 'BAML Learn Worker',
      });
    } catch (err) {
      readyPromise = null;
      reject(err instanceof Error ? err : new Error(String(err)));
      return;
    }

    const onReady = (event: MessageEvent) => {
      if (event.data?.type !== 'ready') return;
      worker.removeEventListener('message', onReady);
      resolve(worker);
    };
    worker.addEventListener('message', onReady);

    worker.postMessage({
      type: 'init',
      initialFiles: { 'baml_src/main.baml': initialCode },
      rootPath: '/workspace',
    });
  });

  return readyPromise;
}
