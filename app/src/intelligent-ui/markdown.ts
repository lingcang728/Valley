/* Markdown + inline formatting for Intelligent UI blocks (escaped, no raw HTML). */

function esc(s: unknown): string {
  return String(s).replace(/[&<>"']/g, (c) => {
    const map: Record<string, string> = {
      "&": "&amp;",
      "<": "&lt;",
      ">": "&gt;",
      '"': "&quot;",
      "'": "&#39;",
    };
    return map[c];
  });
}

let reader: HTMLTextAreaElement | undefined;
/** Models write "caf&eacute;" now and then. A textarea reads such names and never makes elements of them. */
export function unescape(s: string): string {
  if (!/&#?\w+;/.test(s) || typeof document === "undefined") return s;
  reader ??= document.createElement("textarea");
  return s.replace(/&#?\w{2,10};/g, (m) => ((reader!.innerHTML = m), reader!.value));
}

function balanceInline(s: string): string {
  let out = s;
  if ((out.match(/\*\*/g) || []).length % 2 === 1) out += "**";
  if ((out.match(/`/g) || []).length % 2 === 1) out += "`";
  return out;
}

/** Models sometimes slip inline HTML into Text children; turn common tags into Markdown, drop the rest. */
function softenInlineHtml(raw: unknown): string {
  return unescape(raw === null || raw === undefined ? "" : String(raw))
    .replace(/<\s*\/?\s*(?:strong|b)\b[^>]*>/gi, "**")
    .replace(/<\s*\/?\s*(?:em|i)\b[^>]*>/gi, "*")
    .replace(/<\s*\/?\s*code\b[^>]*>/gi, "`")
    .replace(/<\s*br\s*\/?\s*>/gi, "\n")
    .replace(/<\s*\/?\s*(?:span|div|p|u|mark|small|big|font|h[1-6]|ul|ol|li|a)\b[^>]*>/gi, "");
}

export function renderInline(raw: unknown): string {
  let text = balanceInline(esc(softenInlineHtml(raw)));
  const codes: string[] = [];

  text = text.replace(/`([^`]+)`/g, (_m, code: string) => {
    codes.push(code);
    return "\u0000" + (codes.length - 1) + "\u0000";
  });

  text = text.replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, (_m, label: string, url: string) => {
    const safe = /^https?:\/\//i.test(url) ? url : "#";
    return '<a href="' + safe + '" target="_blank" rel="noopener noreferrer">' + label + "</a>";
  });

  text = text.replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>");
  text = text.replace(/(^|[^*])\*([^*\n]+)\*(?!\*)/g, "$1<em>$2</em>");

  text = text.replace(/~~([^~\n]+)~~/g, "<del>$1</del>");

  text = text.replace(/\u0000(\d+)\u0000/g, (_m, idx: string) => "<code>" + codes[Number(idx)] + "</code>");
  return text;
}

function isTableSep(line: string): boolean {
  const t = line.trim();
  if (!t || t.indexOf("-") === -1) return false;
  return /^\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)*\|?$/.test(t);
}

function splitTableRow(line: string): string[] {
  return line
    .trim()
    .replace(/^\|/, "")
    .replace(/\|$/, "")
    .split("|")
    .map((c) => c.trim());
}

export function markdownToHtml(src: unknown): string {
  let text = String(src || "").replace(/\r\n/g, "\n");
  const fences = (text.match(/^\s*```/gm) || []).length;
  if (fences % 2 === 1) text += "\n```";

  const lines = text.split("\n");
  const out: string[] = [];
  let para: string[] = [];
  let i = 0;

  const flushPara = () => {
    if (!para.length) return;
    out.push("<p>" + renderInline(para.join("\n")).replace(/\n/g, "<br>") + "</p>");
    para = [];
  };

  while (i < lines.length) {
    const line = lines[i];
    const trimmed = line.trim();

    if (/^```/.test(trimmed)) {
      flushPara();
      const buf: string[] = [];
      i++;
      while (i < lines.length && !/^\s*```/.test(lines[i])) {
        buf.push(lines[i]);
        i++;
      }
      if (i < lines.length) i++;
      out.push('<pre class="iu-md-code"><code>' + esc(buf.join("\n")) + "</code></pre>");
      continue;
    }

    if (!trimmed) {
      flushPara();
      i++;
      continue;
    }

    const hm = /^(#{1,4})\s+(.*)$/.exec(trimmed);
    if (hm) {
      flushPara();
      const level = Math.min(4, hm[1].length + 1);
      out.push("<h" + level + ' class="iu-md-h">' + renderInline(hm[2]) + "</h" + level + ">");
      i++;
      continue;
    }

    if (/^(-{3,}|\*{3,})$/.test(trimmed)) {
      flushPara();
      out.push('<hr class="iu-md-hr">');
      i++;
      continue;
    }

    if (/^>\s?/.test(trimmed)) {
      flushPara();
      const quote: string[] = [];
      while (i < lines.length && /^>\s?/.test(lines[i].trim())) {
        quote.push(lines[i].trim().replace(/^>\s?/, ""));
        i++;
      }
      out.push("<blockquote>" + quote.map(renderInline).join("<br>") + "</blockquote>");
      continue;
    }

    if (trimmed.indexOf("|") !== -1 && i + 1 < lines.length && isTableSep(lines[i + 1])) {
      flushPara();
      const headers = splitTableRow(trimmed);
      i += 2;
      const rows: string[][] = [];
      while (i < lines.length && lines[i].trim() && lines[i].indexOf("|") !== -1) {
        rows.push(splitTableRow(lines[i]));
        i++;
      }
      const thead =
        "<thead><tr>" +
        headers.map((h) => "<th>" + renderInline(h) + "</th>").join("") +
        "</tr></thead>";
      const tbody =
        "<tbody>" +
        rows
          .map(
            (r) =>
              "<tr>" +
              headers
                .map((_, ci) => "<td>" + renderInline(r[ci] === undefined ? "" : r[ci]) + "</td>")
                .join("") +
              "</tr>"
          )
          .join("") +
        "</tbody>";
      out.push('<div class="iu-md-table-wrap"><table class="iu-md-table">' + thead + tbody + "</table></div>");
      continue;
    }

    if (/^[-*]\s+/.test(trimmed)) {
      flushPara();
      const items: string[] = [];
      while (i < lines.length && /^\s*[-*]\s+/.test(lines[i])) {
        items.push(lines[i].replace(/^\s*[-*]\s+/, ""));
        i++;
      }
      out.push("<ul>" + items.map((it) => "<li>" + renderInline(it) + "</li>").join("") + "</ul>");
      continue;
    }

    if (/^\d+[.)]\s+/.test(trimmed)) {
      flushPara();
      const oitems: string[] = [];
      while (i < lines.length && /^\s*\d+[.)]\s+/.test(lines[i])) {
        oitems.push(lines[i].replace(/^\s*\d+[.)]\s+/, ""));
        i++;
      }
      out.push("<ol>" + oitems.map((it) => "<li>" + renderInline(it) + "</li>").join("") + "</ol>");
      continue;
    }

    para.push(trimmed);
    i++;
  }
  flushPara();
  return out.join("");
}
