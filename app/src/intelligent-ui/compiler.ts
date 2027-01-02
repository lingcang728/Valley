/*
 * Intelligent UI compiler (web).
 *
 * Turns a lecture-note block's ui source (Markdown + {{ JS }} + JSX primitives)
 * into a JavaScript program the sandboxed runtime can execute. It is prefix
 * tolerant: every partial source compiles to the best program available, so
 * the same compiler works for token streaming.
 */

export interface CompileBlocks {
  markdown: number;
  jsx: number;
  js: number;
}

export interface CompileResult {
  code: string | null;
  blocks: CompileBlocks;
}

function isWs(ch: string): boolean {
  return ch === " " || ch === "\t" || ch === "\n" || ch === "\r";
}

function readBalancedBraces(src: string, start: number): { content: string; end: number } | null {
  let i = start + 1;
  let depth = 1;
  while (i < src.length) {
    const ch = src[i];
    if (ch === '"' || ch === "'" || ch === "`") {
      const quote = ch;
      i++;
      let closed = false;
      while (i < src.length) {
        if (src[i] === "\\") {
          i += 2;
          continue;
        }
        if (src[i] === quote) {
          i++;
          closed = true;
          break;
        }
        i++;
      }
      if (!closed) return null;
      continue;
    }
    if (ch === "{") {
      depth++;
      i++;
      continue;
    }
    if (ch === "}") {
      depth--;
      i++;
      if (depth === 0) return { content: src.slice(start + 1, i - 1), end: i };
      continue;
    }
    i++;
  }
  return null;
}

/**
 * The finished part of a list that is still being written, such as `{[["a", "b"], ["c"`. Tables and code
 * then grow line by line instead of appearing all at once when their last bracket arrives.
 */
function readPartialList(src: string, start: number): string | null {
  let i = start + 1;
  while (i < src.length && isWs(src[i])) i++;
  if (src[i] !== "[") return null;
  const from = i;
  let depth = 0;
  let good = -1;
  for (; i < src.length; i++) {
    const ch = src[i];
    if (ch === '"' || ch === "'" || ch === "`") {
      const quote = ch;
      for (i++; i < src.length && src[i] !== quote; i++) if (src[i] === "\\") i++;
      if (i >= src.length) break;
      if (depth === 1) good = i + 1;
    } else if (ch === "[" || ch === "{" || ch === "(") depth++;
    else if (ch === "]" || ch === "}" || ch === ")") {
      depth--;
      if (depth === 1) good = i + 1;
      if (depth <= 0) return src.slice(from, i + 1);
    }
  }
  return good < 0 ? null : src.slice(from, good) + "]";
}

function readJsBlock(src: string, start: number): { content: string; end: number } | null {
  let i = start + 2;
  let depth = 0;
  while (i < src.length) {
    const ch = src[i];
    if (ch === '"' || ch === "'" || ch === "`") {
      const quote = ch;
      i++;
      let closed = false;
      while (i < src.length) {
        if (src[i] === "\\") {
          i += 2;
          continue;
        }
        if (src[i] === quote) {
          i++;
          closed = true;
          break;
        }
        i++;
      }
      if (!closed) return null;
      continue;
    }
    if (ch === "{") {
      depth++;
      i++;
      continue;
    }
    if (ch === "}") {
      if (depth === 0 && src[i + 1] === "}") {
        return { content: src.slice(start + 2, i), end: i + 2 };
      }
      if (depth > 0) depth--;
      i++;
      continue;
    }
    i++;
  }
  return null;
}

function makeCall(name: string, propsExpr: string, children: string[]): string {
  return "h(" + JSON.stringify(name) + ", " + propsExpr + (children.length ? ", " + children.join(", ") : "") + ")";
}

function isPartialCloseTag(src: string, p: number): boolean {
  const rest = src.slice(p);
  return (
    /^<\/[A-Z][A-Za-z0-9]*\s*$/.test(rest) ||
    /^<\/$/.test(rest) ||
    /^<\/[A-Z]?[A-Za-z0-9]*$/.test(rest)
  );
}

const attrsExpr = (attrs: Array<[string, string]>) => "{" + attrs.map(([k, v]) => JSON.stringify(k) + ": " + v).join(", ") + "}";

interface ParsedElement {
  expr: string;
  end: number;
  closed: boolean;
}

/** Attributes that hold a list, which can be shown line by line while it is written. */
const LISTS = /^(?:rows|lines|head)$/;

/** Names the block has declared in its `{{ }}` parts so far. */
let declared = new Set<string>();

function parseElement(src: string, start: number): ParsedElement | null {
  let p = start + 1;
  const nameMatch = /^[A-Z][A-Za-z0-9]*/.exec(src.slice(p));
  if (!nameMatch) return null;
  const name = nameMatch[0];
  p += name.length;

  const attrs: Array<[string, string]> = [];
  let selfClosing = false;
  let startTagDone = false;

  /** A tag still being written shows nothing, except a table or a code list whose lines have begun. */
  const unfinished = (): ParsedElement | null =>
    attrs.some(([k]) => LISTS.test(k)) ? { expr: makeCall(name, attrsExpr(attrs), []), end: src.length, closed: false } : null;

  while (p < src.length) {
    while (p < src.length && isWs(src[p])) p++;
    if (p >= src.length) return unfinished();
    if (src[p] === "/" && src[p + 1] === ">") {
      selfClosing = true;
      p += 2;
      startTagDone = true;
      break;
    }
    if (src[p] === ">") {
      p += 1;
      startTagDone = true;
      break;
    }
    const nm = /^[A-Za-z_][A-Za-z0-9_-]*/.exec(src.slice(p));
    if (!nm) return unfinished();
    const key = nm[0];
    p += key.length;
    while (p < src.length && isWs(src[p])) p++;
    // The value may be about to follow.
    if (p >= src.length) return unfinished();
    let valueExpr = "true";
    if (src[p] === "=") {
      p++;
      while (p < src.length && isWs(src[p])) p++;
      if (p >= src.length) return unfinished();
      if (src[p] === '"' || src[p] === "'") {
        const q = src[p];
        p++;
        let val = "";
        let closedVal = false;
        // `"${day * 20}%"` is worked out as well; a value that is nothing but one expression keeps its type.
        const pieces: string[] = [];
        const cut = () => (val && pieces.push(JSON.stringify(val)), (val = ""));
        while (p < src.length) {
          if (src[p] === "\\" && p + 1 < src.length) {
            val += src[p + 1];
            p += 2;
            continue;
          }
          if (src[p] === "$" && src[p + 1] === "{") {
            const r = readBalancedBraces(src, p + 1);
            if (!r) return unfinished();
            cut();
            pieces.push("(" + r.content + ")");
            p = r.end;
            continue;
          }
          if (src[p] === q) {
            p++;
            closedVal = true;
            break;
          }
          val += src[p];
          p++;
        }
        if (!closedVal) return unfinished();
        if (!pieces.length) valueExpr = JSON.stringify(val);
        else {
          cut();
          valueExpr = pieces.length === 1 ? pieces[0] : "__join(" + pieces.join(", ") + ")";
        }
      } else if (src[p] === "{") {
        const braced = readBalancedBraces(src, p);
        if (!braced) {
          const list = LISTS.test(key) ? readPartialList(src, p) : null;
          if (list) attrs.push([key, "(" + list + ")"]);
          return unfinished();
        }
        valueExpr = "(" + braced.content + ")";
        p = braced.end;
      } else {
        const vm = /^[^\s>]+/.exec(src.slice(p));
        if (!vm) return unfinished();
        valueExpr = JSON.stringify(vm[0]);
        p += vm[0].length;
      }
    }
    attrs.push([key, valueExpr]);
  }
  if (!startTagDone) return unfinished();

  const propsExpr = attrsExpr(attrs);

  if (selfClosing) {
    return { expr: makeCall(name, propsExpr, []), end: p, closed: true };
  }

  const children: string[] = [];
  let parts: string[] = [];

  const flushText = () => {
    if (!parts.length) return;
    if (parts.length === 1) children.push(parts[0]);
    else children.push("__join(" + parts.join(", ") + ")");
    parts = [];
  };

  while (p < src.length) {
    const ch = src[p];
    if (ch === "<") {
      const next = src[p + 1];
      if (next === "/") {
        const cm = /^<\/([A-Z][A-Za-z0-9]*)\s*>/.exec(src.slice(p));
        if (cm) {
          flushText();
          if (cm[1] === name) {
            p += cm[0].length;
            return { expr: makeCall(name, propsExpr, children), end: p, closed: true };
          }
          return { expr: makeCall(name, propsExpr, children), end: p, closed: true };
        }
        if (isPartialCloseTag(src, p)) {
          flushText();
          return { expr: makeCall(name, propsExpr, children), end: src.length, closed: false };
        }
        parts.push(JSON.stringify("</"));
        p += 2;
        continue;
      }
      if (next && /[A-Z]/.test(next)) {
        flushText();
        const child = parseElement(src, p);
        if (!child) {
          return { expr: makeCall(name, propsExpr, children), end: src.length, closed: false };
        }
        children.push(child.expr);
        p = child.end;
        if (!child.closed) {
          return { expr: makeCall(name, propsExpr, children), end: src.length, closed: false };
        }
        continue;
      }
      // The very end: a tag may be about to start.
      if (next === undefined) break;
      parts.push(JSON.stringify("<"));
      p++;
      continue;
    }
    if (ch === "$" && src[p + 1] === "{") {
      const r = readBalancedBraces(src, p + 1);
      if (!r) {
        flushText();
        return { expr: makeCall(name, propsExpr, children), end: src.length, closed: false };
      }
      parts.push("String((" + r.content + "))");
      p = r.end;
      continue;
    }
    // `{open ? "a" : "b"}` without the dollar sign, as in ordinary JSX. Only when it uses something the
    // block has declared: a pair of braces in a sentence is just text.
    if (ch === "{") {
      const r = readBalancedBraces(src, p);
      const uses = (code: string) => [...code.matchAll(/[A-Za-z_$][\w$]*/g)].some((m) => declared.has(m[0]));
      // Still being written: wait for the end rather than show code.
      if (!r && declared.size && (/^\{[\s!(]*\w*$/.test(src.slice(p)) || uses(src.slice(p)))) break;
      if (r && uses(r.content)) {
        parts.push("String((" + r.content + "))");
        p = r.end;
        continue;
      }
    }
    let q = p + 1;
    while (q < src.length && src[q] !== "<" && src[q] !== "{" && !(src[q] === "$" && src[q + 1] === "{")) q++;
    parts.push(JSON.stringify(src.slice(p, q)));
    p = q;
  }

  flushText();
  return { expr: makeCall(name, propsExpr, children), end: src.length, closed: false };
}

function isBoundaryAtLineStart(src: string, i: number): boolean {
  let j = i;
  while (j < src.length && (src[j] === " " || src[j] === "\t")) j++;
  if (src[j] === "{" && src[j + 1] === "{") return true;
  if (src[j] === "<" && /[A-Z]/.test(src[j + 1] || "")) return true;
  return false;
}

function readMarkdownChunk(src: string, start: number): { text: string; end: number } {
  let i = start;
  let inFence = false;
  let atLineStart = i === 0 || src[i - 1] === "\n";
  while (i < src.length) {
    if (atLineStart && !inFence && isBoundaryAtLineStart(src, i)) break;
    let lineEnd = src.indexOf("\n", i);
    if (lineEnd === -1) lineEnd = src.length;
    const line = src.slice(i, lineEnd);
    if (/^\s*```/.test(line)) inFence = !inFence;
    i = lineEnd < src.length ? lineEnd + 1 : lineEnd;
    atLineStart = true;
  }
  return { text: src.slice(start, i), end: i };
}

/** Older saved notes sometimes had a JS block or JSX wrapped in a Markdown code fence. */
function unwrapFencedBlocks(src: string): string {
  return src.replace(/```[A-Za-z0-9_-]*[ \t]*\r?\n([\s\S]*?)\r?\n```/g, (whole, body: string) => {
    const t = body.trim();
    return t.startsWith("{{") || /^<[A-Z]/.test(t) ? body : whole;
  });
}

export function compile(source: string): CompileResult {
  const src = unwrapFencedBlocks(String(source || ""));
  const jsBlocks: string[] = [];
  declared = new Set();
  const items: string[] = [];
  const blocks: CompileBlocks = { markdown: 0, jsx: 0, js: 0 };
  const n = src.length;
  let i = 0;

  while (i < n) {
    let k = i;
    while (k < n && isWs(src[k])) k++;
    if (k >= n) break;

    if (src[k] === "{" && src[k + 1] === "{") {
      const block = readJsBlock(src, k);
      if (!block) break;
      jsBlocks.push(block.content);
      for (const m of block.content.matchAll(/\b(?:const|let|var|function)\s+(?:\[([^\]]*)\]|(\w+))/g))
        (m[1] ?? m[2]).split(",").forEach((n) => declared.add(n.trim()));
      blocks.js++;
      i = block.end;
      continue;
    }

    if (src[k] === "<" && /[A-Z]/.test(src[k + 1] || "")) {
      const el = parseElement(src, k);
      if (!el) break;
      items.push(el.expr);
      blocks.jsx++;
      i = el.end;
      continue;
    }

    const md = readMarkdownChunk(src, i);
    const text = md.text.replace(/^\n+/, "").replace(/\s+$/, "");
    if (text.trim()) {
      items.push("h(\"Markdown\", { md: " + JSON.stringify(text) + " })");
      blocks.markdown++;
    }
    if (md.end <= i) break;
    i = md.end;
  }

  if (!items.length) return { code: null, blocks };

  const body: string[] = [];
  if (jsBlocks.length) body.push(jsBlocks.join("\n"));
  body.push("var __out = [];");
  for (const item of items) body.push("__out.push(" + item + ");");
  body.push('return h("Stack", { gap: "md" }, __out);');

  return {
    code: "(function () {\n" + body.join("\n") + "\n})()",
    blocks,
  };
}
