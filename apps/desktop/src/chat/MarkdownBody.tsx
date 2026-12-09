import { Fragment, memo, useLayoutEffect, useMemo, useRef, type ComponentProps } from 'react';
import Markdown, { type Components } from 'react-markdown';
import rehypeKatex from 'rehype-katex';
import { openLink } from '../bridge/client';
import { FileLink } from '../files/FileLink';
import { conversationLinkHref, fileLinkPath, linkKind } from '../files/links';
import { remarkHeadingIds } from './headings';
import { markdownSyntax, splitMarkdownBlocks } from './markdownBlocks';
import { remarkMathDelimiters } from './math';
import 'katex/dist/katex.min.css';
import './MarkdownBody.css';

type MarkdownOptions = Omit<ComponentProps<typeof Markdown>, 'children'>;
const MarkdownBlock = memo(function MarkdownBlock({ text, options }: { text: string; options: MarkdownOptions }) {
  return <Markdown {...options}>{text}</Markdown>;
});

export const MarkdownBody = memo(function MarkdownBody({
  text,
  report,
  onOpenFile,
  components,
  headingIds = false,
  streaming = false,
}: {
  text: string;
  report: (error: unknown) => void;
  onOpenFile?: (href: string) => Promise<void>;
  components?: Components;
  headingIds?: boolean;
  streaming?: boolean;
}) {
  const previous = useRef<ReturnType<typeof splitMarkdownBlocks> | undefined>(undefined);
  const blocks = useMemo(
    () => (streaming && !headingIds ? splitMarkdownBlocks(text, previous.current) : undefined),
    [headingIds, streaming, text],
  );
  useLayoutEffect(() => {
    previous.current = blocks;
  }, [blocks]);
  const options = useMemo<MarkdownOptions>(
    () => ({
      remarkPlugins: [...markdownSyntax, remarkMathDelimiters, ...(headingIds ? [remarkHeadingIds] : [])],
      rehypePlugins: [[rehypeKatex, { trust: false, maxExpand: 1000, maxSize: 10, errorColor: 'inherit' }]],
      skipHtml: true,
      urlTransform: (url, key) => {
        if (url.startsWith('#') && headingIds) return url;
        const href = key === 'href' && onOpenFile && !headingIds ? conversationLinkHref(url) : url;
        return linkKind(href) === 'unsupported' ? '' : href;
      },
      components: {
        a: ({ href, children }) => {
          if (!href) return <>{children}</>;
          const kind = linkKind(href);
          if (kind === 'file')
            return (
              <FileLink
                href={href}
                path={fileLinkPath(href, true)}
                onOpen={onOpenFile && (() => onOpenFile(href))}
                report={report}
              >
                {children}
              </FileLink>
            );
          return (
            <a
              href={href}
              onClick={(event) => {
                event.preventDefault();
                if (kind === 'web') void openLink(href).catch(report);
                else if (onOpenFile) void onOpenFile(href).catch(report);
                else report(new Error('Open this conversation in its workspace to view the file.'));
              }}
            >
              {children}
            </a>
          );
        },
        img: () => null,
        ...components,
      },
    }),
    [components, headingIds, onOpenFile, report],
  );
  if (!blocks?.completed.length) return <MarkdownBlock text={text} options={options} />;
  return (
    <>
      {blocks.completed.map((block, index) => (
        <Fragment key={index}>
          <MarkdownBlock text={block} options={options} />
          {'\n'}
        </Fragment>
      ))}
      <MarkdownBlock text={blocks.tail} options={options} />
    </>
  );
});
