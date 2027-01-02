import { compile } from "./compiler";
import type { VNode } from "./primitives";
import { sandboxDocument } from "./runtime-source";

export interface EvalResult {
  tree: VNode | null;
  operable: boolean;
}

const MAX_CACHE = 400;
const cache = new Map<string, EvalResult>();
const inflight = new Map<string, Promise<EvalResult>>();
const compiledCache = new Map<string, string | null>();

let sharedFrame: HTMLIFrameElement | null = null;
let sharedReady = false;
let seq = 0;
let listenerAttached = false;

interface PendingReq {
  reqId: number;
  code: string;
  resolve: (r: EvalResult) => void;
  reject: (err: Error) => void;
}
const waitingReady: PendingReq[] = [];
const pendingById = new Map<number, PendingReq>();

function compileCached(source: string): string | null {
  if (compiledCache.has(source)) return compiledCache.get(source)!;
  const code = compile(source).code;
  if (compiledCache.size >= MAX_CACHE) {
    const first = compiledCache.keys().next().value;
    if (first !== undefined) compiledCache.delete(first);
  }
  compiledCache.set(source, code);
  return code;
}

function putCache(source: string, res: EvalResult) {
  if (cache.has(source)) cache.delete(source);
  else if (cache.size >= MAX_CACHE) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
  cache.set(source, res);
}

function ensureSharedSandbox() {
  if (sharedFrame && sharedFrame.isConnected) return;
  if (!listenerAttached) {
    listenerAttached = true;
    window.addEventListener("message", (e: MessageEvent) => {
      if (!sharedFrame || e.source !== sharedFrame.contentWindow) return;
      const msg = e.data;
      if (!msg || typeof msg !== "object") return;
      if (msg.type === "ready") {
        sharedReady = true;
        const win = sharedFrame.contentWindow;
        if (!win) return;
        for (const req of waitingReady.splice(0)) {
          pendingById.set(req.reqId, req);
          win.postMessage({ type: "eval", reqId: req.reqId, code: req.code }, "*");
        }
      } else if (msg.type === "eval-result") {
        const req = pendingById.get(msg.reqId);
        if (!req) return;
        pendingById.delete(msg.reqId);
        req.resolve({ tree: (msg.tree as VNode | null) ?? null, operable: !!msg.operable });
      } else if (msg.type === "eval-error") {
        const req = pendingById.get(msg.reqId);
        if (!req) return;
        pendingById.delete(msg.reqId);
        req.reject(new Error(String(msg.message || "runtime error")));
      }
    });
  }
  const frame = document.createElement("iframe");
  frame.setAttribute("sandbox", "allow-scripts");
  frame.setAttribute("aria-hidden", "true");
  frame.setAttribute("tabindex", "-1");
  frame.style.cssText =
    "position:fixed;left:-9999px;top:0;width:1px;height:1px;opacity:0;pointer-events:none;border:0;";
  frame.srcdoc = sandboxDocument();
  sharedFrame = frame;
  sharedReady = false;
  document.body.appendChild(frame);
}

/** Pre-boot the shared sandbox iframe during idle time so the first talk opens without iframe startup latency. */
export function warmSandbox() {
  if (typeof document === "undefined" || sharedFrame) return;
  const boot = () => ensureSharedSandbox();
  if ("requestIdleCallback" in window) requestIdleCallback(boot, { timeout: 1200 });
  else setTimeout(boot, 250);
}

/** Synchronous cache lookup for an already-evaluated block source. */
export function getCachedBlock(source: string): EvalResult | undefined {
  return cache.get(source);
}

/**
 * Evaluate a finished block's source in the shared sandbox iframe (with LRU cache + in-flight dedupe).
 * Static blocks never need to spawn their own iframe; interactive blocks get their initial frame
 * synchronously from cache and lazily spin up a dedicated stateful iframe after mount.
 */
export function evalBlock(source: string): Promise<EvalResult> {
  const hit = cache.get(source);
  if (hit) return Promise.resolve(hit);
  const existing = inflight.get(source);
  if (existing) return existing;

  let code: string | null;
  try {
    code = compileCached(source);
  } catch (err) {
    return Promise.reject(err);
  }
  if (!code) {
    const empty: EvalResult = { tree: null, operable: false };
    putCache(source, empty);
    return Promise.resolve(empty);
  }

  ensureSharedSandbox();
  const reqId = ++seq;
  const p = new Promise<EvalResult>((resolve, reject) => {
    const req: PendingReq = { reqId, code: code!, resolve, reject };
    if (sharedReady && sharedFrame?.contentWindow) {
      pendingById.set(reqId, req);
      sharedFrame.contentWindow.postMessage({ type: "eval", reqId, code }, "*");
    } else {
      waitingReady.push(req);
    }
  })
    .then((res) => {
      putCache(source, res);
      return res;
    })
    .finally(() => {
      inflight.delete(source);
    });
  inflight.set(source, p);
  return p;
}
