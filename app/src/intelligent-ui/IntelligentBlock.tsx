import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import "./intelligent-ui.css";
import { compile } from "./compiler";
import { Drafting, Tree, type Fire, type VNode } from "./primitives";
import { sandboxDocument } from "./runtime-source";
import { evalBlock, getCachedBlock } from "./sandbox";

interface Props {
  blockId: string;
  source: string;
  /** The source is still streaming in: transient compile/runtime errors are expected until it closes. */
  drafting?: boolean;
  /** Called when a finished source is on the page, so spots can be recollected. */
  onRendered?: (blockId: string) => void;
  /** Shown instead when the source cannot be drawn. */
  fallback?: ReactNode;
}

/** Whether anything in the block reacts to the reader. */
const operable = (v: VNode | null): boolean => !!v && (!!v.e?.length || v.c.some((c) => typeof c !== "string" && operable(c)));

/**
 * Renders one lecture-note block written in the Intelligent UI format.
 *
 * Finished static blocks evaluate inside a single shared pre-warmed sandboxed iframe
 * (opaque origin, CSP default-src 'none') and cache their serializable tree by source,
 * so opening a talk never spawns dozens of iframes at once. Interactive blocks render
 * immediately from the shared evaluator/cache and attach a dedicated stateful sandbox
 * lazily (or immediately on first interaction) so hook state stays isolated per block.
 */
export function IntelligentBlock({ blockId, source, drafting, onRendered, fallback }: Props) {
  const [failed, setFailed] = useState(false);
  const initialCached = !drafting ? getCachedBlock(source) : undefined;
  const [tree, setTree] = useState<VNode | null>(() => initialCached?.tree ?? null);

  const iframeRef = useRef<HTMLIFrameElement | null>(null);
  const readyRef = useRef(false);
  const latestCodeRef = useRef<string | null>(null);
  const sentCodeRef = useRef<string | null>(null);
  const busyRef = useRef(false);
  const queuedEventsRef = useRef<Array<{ vid: string; event: string; args: unknown[] }>>([]);
  const draftingRef = useRef(drafting);
  draftingRef.current = drafting;
  const sourceRef = useRef(source);
  sourceRef.current = source;
  const onRenderedRef = useRef(onRendered);
  onRenderedRef.current = onRendered;
  const notifiedSourceRef = useRef<string | null>(initialCached ? source : null);

  /** Dedicated stateful sandbox for drafting or interactive blocks. */
  const openDedicated = useCallback(() => {
    if (iframeRef.current) return;
    const frame = document.createElement("iframe");
    frame.setAttribute("sandbox", "allow-scripts");
    frame.setAttribute("aria-hidden", "true");
    frame.setAttribute("tabindex", "-1");
    frame.style.cssText =
      "position:fixed;left:-9999px;top:0;width:1px;height:1px;opacity:0;pointer-events:none;border:0;";
    frame.srcdoc = sandboxDocument();
    iframeRef.current = frame;
    readyRef.current = false;
    sentCodeRef.current = null;
    busyRef.current = false;
    document.body.appendChild(frame);
  }, []);

  const closeDedicated = useCallback(() => {
    iframeRef.current?.remove();
    iframeRef.current = null;
    readyRef.current = false;
    busyRef.current = false;
    sentCodeRef.current = null;
    queuedEventsRef.current.length = 0;
  }, []);

  const flushEvents = useCallback(() => {
    const win = iframeRef.current?.contentWindow;
    if (!win || !readyRef.current || busyRef.current || !queuedEventsRef.current.length) return;
    for (const ev of queuedEventsRef.current.splice(0)) {
      win.postMessage({ type: "event", vid: ev.vid, event: ev.event, args: ev.args }, "*");
    }
  }, []);

  const pushDedicatedProgram = useCallback(() => {
    const code = latestCodeRef.current;
    if (!code) return;
    if (sentCodeRef.current === code || busyRef.current) return;
    openDedicated();
    const frame = iframeRef.current;
    if (!readyRef.current || !frame?.contentWindow) return;
    sentCodeRef.current = code;
    busyRef.current = true;
    frame.contentWindow.postMessage({ type: "program", code }, "*");
  }, [openDedicated]);

  /** The finished block is on the page: its parts can be tied to the talk now. */
  const landed = useCallback(() => {
    if (draftingRef.current || busyRef.current || notifiedSourceRef.current === sourceRef.current) return;
    notifiedSourceRef.current = sourceRef.current;
    onRenderedRef.current?.(blockId);
  }, [blockId]);

  const attachInteractive = useCallback((src: string) => {
    try {
      const code = compile(src).code;
      latestCodeRef.current = code;
      if (code) pushDedicatedProgram();
    } catch {}
  }, [pushDedicatedProgram]);

  useEffect(() => {
    const next = () => {
      busyRef.current = false;
      pushDedicatedProgram();
      flushEvents();
    };

    const onMessage = (e: MessageEvent) => {
      const frame = iframeRef.current;
      if (!frame || e.source !== frame.contentWindow) return;
      const msg = e.data;
      if (!msg || typeof msg !== "object") return;
      if (msg.type === "ready") {
        readyRef.current = true;
        pushDedicatedProgram();
      } else if (msg.type === "tree") {
        setTree(msg.tree as VNode);
        next();
        landed();
        // Most blocks are still pictures. A sandbox is only kept for those that can be operated.
        if (!draftingRef.current && !busyRef.current && !operable(msg.tree)) closeDedicated();
      } else if (msg.type === "runtime-error") {
        if (!draftingRef.current) console.warn("Note block", blockId, msg.message);
        next();
      }
    };

    window.addEventListener("message", onMessage);
    return () => {
      window.removeEventListener("message", onMessage);
      closeDedicated();
    };
  }, [blockId, pushDedicatedProgram, flushEvents, landed, closeDedicated]);

  useEffect(() => {
    let cancelled = false;
    let idleHandle: number | null = null;

    if (drafting || iframeRef.current) {
      let code: string | null;
      try {
        code = compile(source).code;
      } catch (err: any) {
        if (!drafting) {
          console.warn("Note block", blockId, err?.message || err);
          setFailed(true);
        }
        return;
      }
      latestCodeRef.current = code;
      if (code) pushDedicatedProgram();
      else if (!drafting) setTree(null);
      if (!drafting && sentCodeRef.current === latestCodeRef.current && !busyRef.current) landed();
      return;
    }

    const scheduleInteractive = (src: string) => {
      // Spin up the dedicated stateful sandbox after the open animation settles so zoomIn never stalls.
      const boot = () => {
        idleHandle = null;
        if (!cancelled && sourceRef.current === src && !iframeRef.current) attachInteractive(src);
      };
      idleHandle = window.setTimeout(boot, 520);
    };

    const cached = getCachedBlock(source);
    if (cached) {
      setTree(cached.tree);
      landed();
      if (cached.operable) scheduleInteractive(source);
      return () => {
        cancelled = true;
        if (idleHandle !== null) clearTimeout(idleHandle);
      };
    }

    evalBlock(source)
      .then((res) => {
        if (cancelled) return;
        setTree(res.tree);
        landed();
        if (res.operable) scheduleInteractive(source);
      })
      .catch((err: any) => {
        if (cancelled) return;
        console.warn("Note block", blockId, err?.message || err);
        setFailed(true);
      });

    return () => {
      cancelled = true;
      if (idleHandle !== null) clearTimeout(idleHandle);
    };
  }, [blockId, source, drafting, pushDedicatedProgram, attachInteractive, landed]);

  const fire = useCallback<Fire>(
    (vid, event, args) => {
      const win = iframeRef.current?.contentWindow;
      if (win && readyRef.current && !busyRef.current) {
        win.postMessage({ type: "event", vid, event, args }, "*");
        return;
      }
      // User clicked an interactive control before the idle timer booted its dedicated sandbox: boot immediately!
      queuedEventsRef.current.push({ vid, event, args });
      if (!iframeRef.current) attachInteractive(sourceRef.current);
    },
    [attachInteractive],
  );

  return (
    <div className="iu-root">
      <Drafting.Provider value={!!drafting}>{tree ? <Tree v={tree} fire={fire} /> : failed ? fallback : null}</Drafting.Provider>
    </div>
  );
}
