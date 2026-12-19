// biome-ignore-all lint/style/useFilenamingConvention: Preserve the existing public class filename.

import type { RuntimePort } from '../runtime-port';
import type { WorkerInMessage, WorkerOutMessage } from '../worker-protocol';

export class WorkerRuntimePort implements RuntimePort {
  private _handlers = new Set<(msg: WorkerOutMessage) => void>();
  private _worker: Worker;
  private _listener: (event: MessageEvent) => void;

  constructor(worker: Worker) {
    this._worker = worker;

    this._listener = (event: MessageEvent) => {
      const data = event.data;
      if (!data || typeof data !== 'object' || !('type' in data)) return;

      const msg = data as WorkerOutMessage;
      for (const handler of this._handlers) {
        handler(msg);
      }
    };

    worker.addEventListener('message', this._listener);
  }

  postMessage(msg: WorkerInMessage): void {
    this._worker.postMessage(msg);
  }

  onMessage(handler: (msg: WorkerOutMessage) => void): () => void {
    this._handlers.add(handler);
    return () => {
      this._handlers.delete(handler);
    };
  }

  dispose(): void {
    this._worker.removeEventListener('message', this._listener);
    this._handlers.clear();
  }
}
