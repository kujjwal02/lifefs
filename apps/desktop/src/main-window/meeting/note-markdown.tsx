// The note as formatted text. react-markdown parses to React elements, never to raw HTML, so a
// note cannot inject markup into the window.
import Markdown, { type Components } from "react-markdown";

const parts: Components = {
  h1: ({ children }) => <h2 className="mt-5 text-title">{children}</h2>,
  h2: ({ children }) => <h3 className="mt-4 text-body font-semibold">{children}</h3>,
  h3: ({ children }) => <h4 className="mt-3 text-body font-semibold text-muted">{children}</h4>,
  p: ({ children }) => <p className="mt-2">{children}</p>,
  ul: ({ children }) => <ul className="mt-2 flex list-disc flex-col gap-1 pl-5">{children}</ul>,
  ol: ({ children }) => <ol className="mt-2 flex list-decimal flex-col gap-1 pl-5">{children}</ol>,
  code: ({ children }) => (
    <code className="rounded-sm bg-subtle px-1 font-mono text-caption">{children}</code>
  ),
  blockquote: ({ children }) => (
    <blockquote className="mt-2 border-l-2 border-line pl-3 text-muted">{children}</blockquote>
  ),
  // A followed link would replace the app inside its own window, so a link shows its address.
  a: ({ children, href }) => (
    <span className="underline decoration-line underline-offset-2" title={href}>
      {children}
    </span>
  ),
};

export function NoteMarkdown({ markdown }: { readonly markdown: string }) {
  return (
    <article className="max-w-note cursor-text text-body select-text">
      <Markdown components={parts}>{markdown}</Markdown>
    </article>
  );
}
