// SPDX-License-Identifier: AGPL-3.0-or-later
// The privacy statement, read from the one file that the repository and the website also use.

import type { ReactNode } from "react";
import statement from "../../PRIVACY.md?raw";
import { inDesktopApp } from "./api";

/** Where the same text is on the web. */
export const PRIVACY_URL = "https://zipflight.org/privacy.html";

type Block = { kind: "h1" | "h2" | "h3" | "p"; text: string } | { kind: "list"; items: string[] };

/** The few forms of Markdown the statement uses: headings, paragraphs, one level of lists. */
function blocks(source: string): Block[] {
  const out: Block[] = [];
  let paragraph: string[] = [];
  let items: string[] | null = null;
  const flush = () => {
    if (paragraph.length > 0) out.push({ kind: "p", text: paragraph.join(" ") });
    paragraph = [];
    if (items) out.push({ kind: "list", items });
    items = null;
  };
  for (const line of source.split("\n")) {
    const heading = /^(#{1,3}) (.*)$/.exec(line);
    if (heading) {
      flush();
      out.push({ kind: `h${heading[1].length}` as "h1" | "h2" | "h3", text: heading[2] });
    } else if (line.startsWith("- ")) {
      if (paragraph.length > 0) flush();
      (items ??= []).push(line.slice(2));
    } else if (line.trim() === "") {
      flush();
    } else if (items && line.startsWith("  ")) {
      items[items.length - 1] += ` ${line.trim()}`;
    } else {
      if (items) flush();
      paragraph.push(line.trim());
    }
  }
  flush();
  return out;
}

/** Links and code inside a line. */
function inline(text: string): ReactNode[] {
  const parts: ReactNode[] = [];
  const pattern = /\[([^\]]+)\]\(([^)]+)\)|`([^`]+)`/g;
  let last = 0;
  for (let found = pattern.exec(text); found; found = pattern.exec(text)) {
    if (found.index > last) parts.push(text.slice(last, found.index));
    if (found[3] !== undefined) {
      parts.push(<code key={found.index}>{found[3]}</code>);
    } else if (inDesktopApp) {
      // The app's window does not open web pages: the address is given to read or copy.
      const address = found[2].replace(/^https?:\/\//, "").replace(/\/$/, "");
      parts.push(found[1] === address ? found[1] : <span key={found.index}>{found[1]} <span className="muted">({address})</span></span>);
    } else {
      parts.push(<a key={found.index} href={found[2]} target="_blank" rel="noopener noreferrer">{found[1]}</a>);
    }
    last = found.index + found[0].length;
  }
  if (last < text.length) parts.push(text.slice(last));
  return parts;
}

export default function Privacy(props: { onBack: () => void }) {
  return (
    <div className="page privacy">
      <p><button className="link" onClick={props.onBack}>‹ Back</button></p>
      {blocks(statement).map((block, i) => {
        if (block.kind === "list") return <ul key={i}>{block.items.map((item, j) => <li key={j}>{inline(item)}</li>)}</ul>;
        if (block.kind === "h1") return <h2 key={i}>{block.text}</h2>;
        if (block.kind === "h2") return <h3 key={i}>{block.text}</h3>;
        if (block.kind === "h3") return <h4 key={i}>{block.text}</h4>;
        return <p key={i}>{inline(block.text)}</p>;
      })}
      <p className="muted small">The same statement is on the web at {PRIVACY_URL.replace("https://", "")}</p>
    </div>
  );
}
