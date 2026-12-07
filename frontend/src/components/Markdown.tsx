import { createContext, useContext, type ComponentProps } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";

const NEW_TAB_ADDRESS = /^(https?:\/\/|mailto:)/i;
const HAS_SCHEME = /^[a-z][a-z0-9+.-]*:/i;

const InLink = createContext(false);

// A relative or blocked (empty) address would only open the hub itself, so it is no link.
function Link({ href = "", children, ...props }: ComponentProps<"a">) {
  if (!href.startsWith("#") && !HAS_SCHEME.test(href)) return <>{children}</>;
  const newTab = NEW_TAB_ADDRESS.test(href) ? { target: "_blank", rel: "noreferrer" } : {};
  return (
    <a {...props} {...newTab} href={href}>
      <InLink value>{children}</InLink>
    </a>
  );
}

// Never loaded: the browser would call whatever address the text names.
function ImageLink({ src, alt }: ComponentProps<"img">) {
  const inLink = useContext(InLink);
  const address = typeof src === "string" ? src : "";
  const label = alt || address;
  // A link cannot hold another one.
  if (inLink) return <>{label}</>;
  return <Link href={address}>{label}</Link>;
}

const components: Components = {
  a: ({ node: _node, ...props }) => <Link {...props} />,
  img: ({ node: _node, ...props }) => <ImageLink {...props} />,
};

// The base styles of the page strip lists, headings and tables, so they are given back here.
const styles = [
  "flex flex-col gap-2 [overflow-wrap:anywhere]",
  // Single line breaks stay, as written. A `<br>` comes with a newline, which would double it.
  "[&_p]:whitespace-pre-line [&_p_br]:hidden",
  "[&_a]:underline [&_a]:underline-offset-4",
  "[&_h1]:text-lg [&_h1]:font-semibold [&_h2]:text-base [&_h2]:font-semibold",
  "[&_:is(h3,h4,h5,h6)]:font-semibold",
  "[&_ul]:list-disc [&_ul]:pl-5 [&_ol]:list-decimal [&_ol]:pl-5 [&_.contains-task-list]:list-none",
  "[&_blockquote]:border-l-2 [&_blockquote]:pl-3 [&_blockquote]:text-muted-foreground",
  "[&_code]:rounded [&_code]:bg-muted [&_code]:px-1 [&_code]:font-mono",
  "[&_pre]:overflow-x-auto [&_pre]:rounded-md [&_pre]:bg-muted [&_pre]:p-2 [&_pre_code]:p-0",
  "[&_table]:block [&_table]:overflow-x-auto",
  "[&_th]:border [&_th]:px-2 [&_th]:py-1 [&_td]:border [&_td]:px-2 [&_td]:py-1",
].join(" ");

/** Text written in Markdown. HTML in it is shown as text, never rendered. */
export function Markdown({ text }: { text: string }) {
  return (
    <div className={styles}>
      <ReactMarkdown remarkPlugins={[remarkGfm]} components={components}>
        {text}
      </ReactMarkdown>
    </div>
  );
}
