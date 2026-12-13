import { Component, createContext, type ReactNode } from 'react';

type RestoreReading = () => void;
interface Reading {
  rowKey?: string;
  beforeLayout?(): RestoreReading | undefined;
}

export const MarkdownReading = createContext<Reading>({});

/** Only a cold, deferred document can replace a short pending row above the reader.
 * Snapshot at React commit, after any scrolling that happened while parsing. */
interface Props {
  pending: boolean;
  children: ReactNode;
  beforeLayout: Reading['beforeLayout'];
}

export class MarkdownLayout extends Component<Props, unknown, RestoreReading | null> {
  getSnapshotBeforeUpdate(previous: Props) {
    return previous.pending && !this.props.pending ? this.props.beforeLayout?.() ?? null : null;
  }

  componentDidUpdate(_previous: Props, _state: unknown, restore?: RestoreReading | null) {
    restore?.();
  }

  render() {
    return this.props.children;
  }
}
