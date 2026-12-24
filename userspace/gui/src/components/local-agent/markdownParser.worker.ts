import { parseMarkdown, formatDecisionProse } from './markdownGrammar';

self.onmessage = ({ data }: MessageEvent<{ text: string; decisionProse: boolean }>) => {
  try {
    const text = data.decisionProse ? formatDecisionProse(data.text) : data.text;
    self.postMessage({ root: parseMarkdown(text).root });
  } catch (reason) {
    self.postMessage({ error: reason instanceof Error ? reason.message : String(reason) });
  }
};
