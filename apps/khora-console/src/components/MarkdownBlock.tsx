import { Fragment, useState, type ReactNode } from 'react';
import { Check, Copy } from 'lucide-react';
import { copyTextToClipboard } from '../clipboard';

interface MarkdownBlockProps {
  text: string;
  className?: string;
}

interface ParsedBlock {
  kind: 'code' | 'text';
  lang?: string;
  content: string;
}

function splitCodeBlocks(raw: string): ParsedBlock[] {
  const blocks: ParsedBlock[] = [];
  const regex = /```([a-zA-Z0-9_+-]*)\r?\n([\s\S]*?)```/g;
  let lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = regex.exec(raw)) !== null) {
    if (match.index > lastIndex) {
      blocks.push({ kind: 'text', content: raw.slice(lastIndex, match.index) });
    }
    blocks.push({
      kind: 'code',
      lang: (match[1] || 'text').trim(),
      content: match[2].replace(/\r?\n$/, ''),
    });
    lastIndex = regex.lastIndex;
  }
  if (lastIndex < raw.length) {
    blocks.push({ kind: 'text', content: raw.slice(lastIndex) });
  }
  return blocks;
}

function renderInline(text: string): ReactNode[] {
  const nodes: ReactNode[] = [];
  const tokenRe = /(`[^`\n]+`|\*\*[^*\n]+\*\*|\*[^*\n]+\*)/g;
  let last = 0;
  let match: RegExpExecArray | null;
  let k = 0;
  while ((match = tokenRe.exec(text)) !== null) {
    if (match.index > last) {
      nodes.push(<Fragment key={`t_${k++}`}>{text.slice(last, match.index)}</Fragment>);
    }
    const tok = match[0];
    if (tok.startsWith('`') && tok.endsWith('`')) {
      nodes.push(
        <code key={`c_${k++}`} className="md-code-inline mono">
          {tok.slice(1, -1)}
        </code>,
      );
    } else if (tok.startsWith('**') && tok.endsWith('**')) {
      nodes.push(<strong key={`b_${k++}`}>{tok.slice(2, -2)}</strong>);
    } else if (tok.startsWith('*') && tok.endsWith('*')) {
      nodes.push(<em key={`i_${k++}`}>{tok.slice(1, -1)}</em>);
    }
    last = tokenRe.lastIndex;
  }
  if (last < text.length) {
    nodes.push(<Fragment key={`e_${k++}`}>{text.slice(last)}</Fragment>);
  }
  return nodes;
}

function CodeFence({ lang, content }: { lang: string; content: string }) {
  const [copied, setCopied] = useState(false);

  const handleCopy = () => {
    void copyTextToClipboard(content).then((ok) => {
      if (!ok) return;
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    });
  };

  return (
    <div className="md-code-wrap">
      <div className="md-code-head mono">
        <span>{lang || 'text'}</span>
        <button
          type="button"
          className="md-copy-btn"
          onClick={handleCopy}
          title="复制代码块"
        >
          {copied ? <Check size={11} /> : <Copy size={11} />}
          <span>{copied ? '已复制' : '复制'}</span>
        </button>
      </div>
      <pre className="md-pre mono">
        <code>{content}</code>
      </pre>
    </div>
  );
}

function renderTextSegment(segment: string, baseKey: string): ReactNode[] {
  const lines = segment.split(/\r?\n/);
  const out: ReactNode[] = [];
  let listItems: string[] = [];

  const flushList = (keySuffix: number) => {
    if (listItems.length === 0) return;
    out.push(
      <ul key={`${baseKey}_ul_${keySuffix}`} className="md-list">
        {listItems.map((item, idx) => (
          <li key={idx}>{renderInline(item)}</li>
        ))}
      </ul>,
    );
    listItems = [];
  };

  lines.forEach((line, idx) => {
    const bulletMatch = line.match(/^\s*[-*•]\s+(.*)$/);
    if (bulletMatch) {
      listItems.push(bulletMatch[1]);
      return;
    }
    flushList(idx);

    const trimmed = line.trim();
    if (!trimmed) {
      if (out.length > 0) {
        out.push(<div key={`${baseKey}_sp_${idx}`} className="md-spacer" />);
      }
      return;
    }

    const headingMatch = line.match(/^(#{1,3})\s+(.*)$/);
    if (headingMatch) {
      const level = headingMatch[1].length;
      out.push(
        <div key={`${baseKey}_h_${idx}`} className={`md-heading md-h${level}`}>
          {renderInline(headingMatch[2])}
        </div>,
      );
      return;
    }

    out.push(
      <div key={`${baseKey}_p_${idx}`} className="md-line">
        {renderInline(line)}
      </div>,
    );
  });

  flushList(lines.length);
  return out;
}

export function MarkdownBlock({ text, className }: MarkdownBlockProps) {
  const blocks = splitCodeBlocks(text);
  return (
    <div className={className ? `md-block ${className}` : 'md-block'}>
      {blocks.map((b, idx) =>
        b.kind === 'code' ? (
          <CodeFence key={idx} lang={b.lang ?? 'text'} content={b.content} />
        ) : (
          <Fragment key={idx}>{renderTextSegment(b.content, `seg_${idx}`)}</Fragment>
        ),
      )}
    </div>
  );
}
