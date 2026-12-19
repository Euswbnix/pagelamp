import type { ReactNode } from "react";

// What stands before and after a sign of a formula.
const BEFORE = "[A-Za-z0-9α-ωΑ-Ω²³¹⁰-ₜ%)\\]]";
const AFTER = "(?=[A-Za-z0-9α-ωΑ-Ω√(\\[−-])";
/**
 * First `*` or `**` between two numbers, letters or brackets: a sign ("0.5*200", "x**2", "2*π*r",
 * "x²*y"), never the start of italics. It takes the character before along, because a lookbehind
 * is a syntax error in the WebKit of older systems. Then bold (one `*` in it may be a sign),
 * italics and code.
 */
const PATTERN = new RegExp(
  [
    `${BEFORE}\\*{1,2}${AFTER}`,
    `\\*\\*(?:[^*]|${BEFORE}\\*${AFTER})+\\*\\*`,
    "\\*[^*\\s][^*]*\\*",
    "`[^`]+`",
  ].join("|"),
  "g",
);

/**
 * The inline markdown a model writes in a paragraph (`**bold**`, `*italic*`, `` `code` ``) as
 * React elements. Everything else stays text: no HTML, links or images from model output.
 */
export function inlineMarkdown(text: string): ReactNode[] {
  const out: ReactNode[] = [];
  let last = 0;
  let key = 0;
  for (const match of text.matchAll(PATTERN)) {
    const token = match[0];
    if (!token.startsWith("*") && !token.startsWith("`")) continue; // a sign: stays text
    const at = match.index;
    if (at > last) out.push(text.slice(last, at));
    if (token.startsWith("**")) out.push(<strong key={key++}>{token.slice(2, -2)}</strong>);
    else if (token.startsWith("`")) out.push(<code key={key++}>{token.slice(1, -1)}</code>);
    else out.push(<em key={key++}>{token.slice(1, -1)}</em>);
    last = at + token.length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}
