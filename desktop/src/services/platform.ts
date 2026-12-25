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
  if (!isTauriDesktop()) return;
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
