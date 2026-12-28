/**
 * Dual-runtime bridge: works identically inside Tauri 2 native desktop WebView
 * AND as a pure static Web app hosted by ZeroClaw gateway.
 */

interface TauriInternals {
  invoke: <T = unknown>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: TauriInternals;
    __CHAOBOT_OPEN_SESSION__?: (sessionId: string) => void;
    __CHAOBOT_SAVE_WINDOW__?: () => void;
    __CHAOBOT_PENDING_SESSION__?: string;
  }
}

export function isTauriDesktop(): boolean {
  return typeof window !== "undefined" && Boolean(window.__TAURI_INTERNALS__?.invoke);
}

/**
 * PRD Security Boundary: Only permit local loopback hosts (`127.0.0.1`, `localhost`, `[::1]`).
 */
export function isLoopbackUrl(rawUrl: string): boolean {
  try {
    const parsed = new URL(rawUrl, window.location.origin);
    const host = parsed.hostname.toLowerCase();
    return host === "127.0.0.1" || host === "localhost" || host === "::1" || host === "[::1]";
  } catch {
    return false;
  }
}

export async function sendNativeNotification(payload: {
  title: string;
  body: string;
  sessionId?: string;
  kind?: "approval" | "completed" | "alert";
  onClick?: () => void;
}): Promise<void> {
  if (isTauriDesktop()) {
    // The Windows resident process subscribes directly to committed events.
    if (navigator.userAgent.includes("Windows")) return;
    try {
      await window.__TAURI_INTERNALS__!.invoke("notify_user", {
        title: payload.title,
        body: payload.body,
        sessionId: payload.sessionId ?? "chaobot",
        kind: payload.kind ?? "alert",
      });
      return;
    } catch {
      // Fallback to Web Notification API below
    }
  }

  if (typeof window !== "undefined" && "Notification" in window) {
    if (Notification.permission === "granted") {
      const n = new Notification(payload.title, { body: payload.body });
      n.onclick = () => {
        window.focus();
        payload.onClick?.();
      };
    }
  }
}

export async function syncTrayBadge(pendingApprovals: number, runningTasks: number): Promise<void> {
  if (!isTauriDesktop() || navigator.userAgent.includes("Windows")) return;
  try {
    await window.__TAURI_INTERNALS__!.invoke("update_tray_summary", {
      pendingApprovals,
      runningTasks,
    });
  } catch {
    // Ignore when tray command is unavailable
  }
}

export function registerNativeSessionDeepLink(handler: (sessionId: string) => void): () => void {
  window.__CHAOBOT_OPEN_SESSION__ = handler;
  const listener = (evt: Event) => {
    const detail = (evt as CustomEvent<{ sessionId?: string }>).detail;
    if (detail?.sessionId) {
      handler(detail.sessionId);
    }
  };
  window.addEventListener("chaobot:open-session", listener);
  return () => {
    window.removeEventListener("chaobot:open-session", listener);
    if (window.__CHAOBOT_OPEN_SESSION__ === handler) {
      delete window.__CHAOBOT_OPEN_SESSION__;
    }
  };
}

export interface WindowSnapshot {
  sessionId: string;
  drafts: Record<string, { text: string; version: number }>;
}

// Only the Windows resident process keeps this snapshot. No web storage or
// browser-facing HTTP endpoint carries the contents of unfinished drafts.
export function registerWindowLifecycle(
  snapshot: () => WindowSnapshot,
  restore: (value: WindowSnapshot | null, target: string | undefined, trayUnavailable: boolean) => void,
  failed: () => void,
): () => void {
  const native = window.__TAURI_INTERNALS__;
  if (!native || !navigator.userAgent.includes("Windows")) return () => {};
  let active = true;
  let closing = false;
  window.__CHAOBOT_SAVE_WINDOW__ = () => {
    if (closing) return;
    closing = true;
    const { sessionId, drafts } = snapshot();
    const nonempty = Object.fromEntries(Object.entries(drafts).filter(([, draft]) => draft.text.length));
    void native.invoke("save_window", { snapshot: { sessionId, drafts: nonempty } }).catch(() => {
      closing = false;
      failed();
    });
  };
  void native.invoke<{ restore: WindowSnapshot | null; target?: string; trayUnavailable: boolean }>("restore_window")
    .then(result => {
      if (!active) return;
      restore(result.restore, window.__CHAOBOT_PENDING_SESSION__ || result.target, result.trayUnavailable);
      delete window.__CHAOBOT_PENDING_SESSION__;
    })
    .catch(() => { if (active) failed(); });
  return () => {
    active = false;
    delete window.__CHAOBOT_SAVE_WINDOW__;
  };
}
