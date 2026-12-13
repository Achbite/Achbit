import type { Root } from 'mdast';

type ParseResult = { root: Root } | { error: string };

interface ParseJob {
  signal: AbortSignal;
  text: string;
  decisionProse: boolean;
  resolve(value: Root): void;
  reject(reason: unknown): void;
  dispose(): void;
}

const queue: ParseJob[] = [];
let running: ParseJob | undefined;
let worker: Worker | undefined;

function releaseWorker() {
  worker?.terminate();
  worker = undefined;
}

function finish(job: ParseJob) {
  if (running !== job) return;
  job.dispose();
  running = undefined;
  if (queue.length) startNext();
  else releaseWorker();
}

function startNext() {
  if (running) return;
  const job = queue.shift();
  if (!job) return;
  running = job;
  const failed = (error: unknown) => {
    if (running !== job) return;
    releaseWorker();
    job.reject(error);
    finish(job);
  };
  // One parser per burst of long messages. Never keep a worker for an idle transcript.
  void import('./markdownParser.worker?worker&inline').then(({ default: MarkdownWorker }) => {
    if (running !== job) return;
    worker ??= new MarkdownWorker();
    worker.onmessage = ({ data }: MessageEvent<ParseResult>) => {
      if (running !== job) return;
      if ('error' in data) job.reject(new Error(data.error));
      else job.resolve(data.root);
      finish(job);
    };
    worker.onerror = event => failed(new Error(event.message || 'markdown_worker_failed'));
    worker.onmessageerror = () => failed(new Error('markdown_worker_message_invalid'));
    worker.postMessage({ text: job.text, decisionProse: job.decisionProse });
  }).catch(failed);
}

export function parseMarkdownDocument(text: string, decisionProse: boolean, signal: AbortSignal): Promise<Root> {
  signal.throwIfAborted();
  return new Promise((resolve, reject) => {
    const job = { signal, text, decisionProse, resolve, reject, dispose: () => signal.removeEventListener('abort', abort) };
    const abort = () => {
      reject(signal.reason);
      if (running === job) {
        // A late parse result must never be delivered to the next view.
        releaseWorker();
        finish(job);
      } else {
        const index = queue.indexOf(job);
        if (index >= 0) queue.splice(index, 1);
        job.dispose();
      }
    };
    signal.addEventListener('abort', abort, { once: true });
    queue.push(job);
    // Collect the effects from the same commit before choosing the first document.
    if (!running && queue.length === 1) queueMicrotask(startNext);
  });
}

/** An explicit navigation can arrive after the initial projection has already mounted. */
export function prioritizeMarkdown(signal: AbortSignal) {
  const index = queue.findIndex(job => job.signal === signal);
  if (index > 0) queue.unshift(...queue.splice(index, 1));
}
