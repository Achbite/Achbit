/** Manual document previews reflow with the Reader; the iframe remains script- and origin-isolated. */
export function HtmlDocumentFrame({ content, title }: { content: string; title: string }) {
  return <div className="document-preview__html-surface">
    <iframe className="document-preview__html" title={title} sandbox="" srcDoc={content} />
  </div>;
}
