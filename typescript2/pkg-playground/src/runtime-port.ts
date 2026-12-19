import type { WorkerOutMessage, WorkerInMessage } from './worker-protocol';

export interface RuntimePort {
  postMessage(msg: WorkerInMessage): void;

  onMessage(handler: (msg: WorkerOutMessage) => void): () => void;

  dispose(): void;
}
