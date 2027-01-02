/*
 * Sandbox runtime source for lecture-note blocks.
 *
 * runtimeMain is serialized with Function.prototype.toString() and embedded in
 * a hidden iframe (sandbox="allow-scripts", opaque origin, CSP default-src
 * 'none'). It executes the compiled program for one note block, owns its hook
 * state and handlers, and posts a serializable UI tree back to the page.
 *
 * Keep this function self-contained: it may only use browser globals available
 * inside the iframe.
 */
export function runtimeMain(): void {
  var stateStore: any[] = [];
  var handlers: Record<string, Record<string, (...args: any[]) => void>> = Object.create(null);
  var currentProgram: string | null = null;
  var hookIndex = 0;
  var running = false;
  var pendingRun = false;
  var rerunScheduled = false;
  var rerunBurst = 0;
  var rerunResetScheduled = false;

  function post(msg: unknown): void {
    parent.postMessage(msg, "*");
  }

  function deny(name: string): () => never {
    return function () {
      throw new Error(name + " blocked by the sandbox");
    };
  }

  // 山谷跑在 WebView2 里，宿主会往每个框架注入自己的通道；这里一律拿掉，模型写的代码碰不到应用接口。
  ["ipc", "__TAURI_INTERNALS__", "__TAURI__", "__TAURI_IPC__", "__TAURI_INVOKE_KEY__", "__TAURI_EVENT_PLUGIN_INTERNALS__", "isTauri"].forEach(function (k) {
    try { Object.defineProperty(window, k, { value: undefined, writable: false, configurable: false }); } catch (e) { try { (window as any)[k] = undefined; } catch (_) {} }
  });
  try { if ((window as any).chrome) Object.defineProperty((window as any).chrome, "webview", { value: undefined, writable: false, configurable: false }); } catch (e) {}
  try {
    Object.defineProperty(window, "fetch", { value: deny("fetch"), writable: false, configurable: false });
  } catch (e) {}
  try {
    Object.defineProperty(window, "XMLHttpRequest", {
      value: function () {
        throw new Error("XMLHttpRequest blocked by the sandbox");
      },
      writable: false,
      configurable: false,
    });
  } catch (e) {}
  try {
    Object.defineProperty(window, "WebSocket", {
      value: function () {
        throw new Error("WebSocket blocked by the sandbox");
      },
      writable: false,
      configurable: false,
    });
  } catch (e) {}

  /** Handlers of the nodes built in this run, until every node has its name. */
  var bound = new WeakMap<object, Record<string, (...args: any[]) => void>>();

  function h(tag: string, props: Record<string, any> | null): any {
    var children = Array.prototype.slice.call(arguments, 2);
    var p: Record<string, any> = {};
    var hs: Record<string, (...args: any[]) => void> | null = null;
    if (props) {
      for (var k in props) {
        if (!Object.prototype.hasOwnProperty.call(props, k)) continue;
        var v = props[k];
        if (typeof v === "function") {
          if (!hs) hs = {};
          hs[k] = v;
        } else if (v !== undefined && typeof v !== "symbol") {
          p[k] = v;
        }
      }
    }

    var flat: any[] = [];
    (function push(list: any[]): void {
      for (var i = 0; i < list.length; i++) {
        var c = list[i];
        if (c === null || c === undefined || c === false || c === true) continue;
        if (Array.isArray(c)) push(c);
        else if (typeof c === "object") flat.push(c);
        else flat.push(String(c));
      }
    })(children);

    var node: any = { t: tag, p: p, c: flat, v: "" };
    if (hs) {
      node.e = Object.keys(hs);
      bound.set(node, hs);
    }
    return node;
  }

  /**
   * Names each node by its place in the tree. A block grows at its end while it is written, so what is
   * already there keeps its name, and the page keeps the element, its state and its position.
   */
  function name(node: any, path: string): void {
    node.v = path;
    var hs = bound.get(node);
    if (hs) handlers[path] = hs;
    for (var i = 0; i < node.c.length; i++) {
      if (typeof node.c[i] === "object") name(node.c[i], path + "." + i);
    }
  }

  function useState(initial: any): [any, (next: any) => void] {
    var idx = hookIndex++;
    if (!(idx in stateStore)) {
      stateStore[idx] = typeof initial === "function" ? initial() : initial;
    }
    var idxRef = idx;
    function set(next: any): void {
      var prev = stateStore[idxRef];
      var value = typeof next === "function" ? next(prev) : next;
      if (Object.is(prev, value)) return;
      stateStore[idxRef] = value;
      scheduleRerun();
    }
    return [stateStore[idx], set];
  }

  function __join(): string {
    var out = "";
    for (var i = 0; i < arguments.length; i++) {
      var x = arguments[i];
      out += x === null || x === undefined ? "" : String(x);
    }
    return out;
  }

  function scheduleRerun(): void {
    if (rerunScheduled) return;
    if (++rerunBurst > 50) {
      post({ type: "runtime-error", phase: "run", message: "Too many state updates during render" });
      return;
    }
    if (!rerunResetScheduled) {
      rerunResetScheduled = true;
      setTimeout(function () {
        rerunBurst = 0;
        rerunResetScheduled = false;
      }, 0);
    }
    rerunScheduled = true;
    queueMicrotask(function () {
      rerunScheduled = false;
      if (currentProgram) run(currentProgram);
    });
  }

  var blockedFetch = deny("fetch");
  var BlockedXHR = function () {
    throw new Error("XMLHttpRequest blocked by the sandbox");
  };
  var BlockedWS = function () {
    throw new Error("WebSocket blocked by the sandbox");
  };
  var blockedStorage = {
    getItem: deny("localStorage"),
    setItem: deny("localStorage"),
    removeItem: deny("localStorage"),
    clear: deny("localStorage"),
  };

  var ARG_NAMES = ["h", "useState", "__join", "fetch", "XMLHttpRequest", "WebSocket", "localStorage"];

  function run(code: string): void {
    currentProgram = code;
    if (running) {
      pendingRun = true;
      return;
    }
    doRun();
  }

  function doRun(): void {
    running = true;
    pendingRun = false;
    try {
      hookIndex = 0;
      for (var k in handlers) delete handlers[k];

      var factory: any;
      try {
        factory = new Function(
          ARG_NAMES.join(","),
          '"use strict"; return (' + currentProgram + ");"
        );
      } catch (e: any) {
        post({ type: "runtime-error", phase: "eval", message: String((e && e.message) || e) });
        return;
      }

      var tree: any;
      try {
        tree = factory(
          h,
          useState,
          __join,
          blockedFetch,
          BlockedXHR,
          BlockedWS,
          blockedStorage
        );
      } catch (e: any) {
        post({ type: "runtime-error", phase: "run", message: String((e && e.message) || e) });
        return;
      }
      if (tree) name(tree, "0");
      post({ type: "tree", tree: tree });
    } finally {
      running = false;
      if (pendingRun) {
        pendingRun = false;
        doRun();
      }
    }
  }

  window.addEventListener("message", function (e: MessageEvent) {
    var msg = e.data;
    if (!msg || typeof msg !== "object") return;

    if (msg.type === "eval") {
      // Stateless one-shot evaluation for the shared sandbox pool: avoids spawning one iframe per static block.
      var reqId = msg.reqId;
      stateStore = [];
      for (var ek in handlers) delete handlers[ek];
      currentProgram = String(msg.code);
      hookIndex = 0;
      try {
        var evalFactory = new Function(
          ARG_NAMES.join(","),
          '"use strict"; return (' + currentProgram + ");"
        );
        var evalTree = evalFactory(
          h,
          useState,
          __join,
          blockedFetch,
          BlockedXHR,
          BlockedWS,
          blockedStorage
        );
        if (evalTree) name(evalTree, "0");
        var hasHandlers = false;
        for (var hk in handlers) {
          hasHandlers = true;
          break;
        }
        post({ type: "eval-result", reqId: reqId, tree: evalTree || null, operable: hasHandlers });
      } catch (err: any) {
        post({ type: "eval-error", reqId: reqId, message: String((err && err.message) || err) });
      } finally {
        stateStore = [];
        for (var ck in handlers) delete handlers[ck];
        currentProgram = null;
      }
      return;
    }

    if (msg.type === "program") {
      rerunBurst = 0;
      run(String(msg.code));
      return;
    }

    if (msg.type === "event") {
      rerunBurst = 0;
      var hs = handlers[msg.vid];
      if (!hs) return;
      var fn = hs[msg.event];
      if (typeof fn !== "function") return;
      try {
        fn.apply(null, msg.args || []);
      } catch (err: any) {
        post({ type: "runtime-error", phase: "event", message: String((err && err.message) || err) });
      }
    }
  });

  post({ type: "ready" });
}

export const runtimeSource = "(" + runtimeMain.toString() + ")();";

export function sandboxDocument(): string {
  const csp =
    "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval'; style-src 'unsafe-inline'; img-src data:; connect-src 'none'";
  return (
    '<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="' +
    csp +
    '"></head><body><script>' +
    runtimeSource +
    "<\/script></body></html>"
  );
}
