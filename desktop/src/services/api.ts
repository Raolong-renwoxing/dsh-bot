import type { DshOptions } from "@/types/chaobot";
import { isLoopbackUrl, isTauriDesktop } from "@/services/platform";
import type {
  BootstrapResponse,
  ConfigUpdatePayload,
  ConnectivityTestResult,
  DshBridgeStatus,
  DshSessionSummary,
  DshTranscriptResponse,
  HealthSnapshot,
  MaskedConfig,
  RoutineItem,
  ToolScanItem,
  WorkerKind,
  WorkerTask,
  WsServerEvent,
} from "@/types/chaobot";

const DEFAULT_GATEWAY_ORIGIN =
  typeof window !== "undefined" && !isTauriDesktop() && isLoopbackUrl(window.location.origin)
    ? window.location.origin
    : "http://127.0.0.1:8787";

/**
 * Loopback-only ChaoBot / ZeroClaw REST & WebSocket client.
 * Never persists API keys or WeCom secrets to localStorage/sessionStorage/console.
 */
export class ZeroClawApiClient {
  private readonly baseUrl: string;

  constructor(baseUrl = DEFAULT_GATEWAY_ORIGIN) {
    if (!isLoopbackUrl(baseUrl)) {
      throw new Error("安全策略禁止连接非本机回环地址的本地服务。");
    }
    this.baseUrl = baseUrl.replace(/\/+$/, "");
  }

  get endpoint(): string {
    return this.baseUrl;
  }

  private async request<T>(path: string, init?: RequestInit, timeoutMs = 18000): Promise<T> {
    const url = `${this.baseUrl}${path}`;
    if (!isLoopbackUrl(url)) {
      throw new Error("已拦截非本机回环请求。");
    }

    const controller = new AbortController();
    const timeout = window.setTimeout(() => controller.abort(), timeoutMs);
    try {
      const res = await fetch(url, {
        ...init,
        signal: controller.signal,
        headers: {
          "Content-Type": "application/json",
          "X-ChaoBot-Client": "desktop-gui",
          ...(init?.headers ?? {}),
        },
      });
      if (!res.ok) {
        throw new Error(`服务响应异常 (${res.status})`);
      }
      return (await res.json()) as T;
    } finally {
      window.clearTimeout(timeout);
    }
  }

  async fetchHealth(): Promise<HealthSnapshot> {
    return this.request<HealthSnapshot>("/api/health", undefined, 3000);
  }

  async fetchBootstrap(): Promise<BootstrapResponse> {
    return this.request<BootstrapResponse>("/api/bootstrap", undefined, 6000);
  }

  async fetchConfig(): Promise<MaskedConfig> {
    return this.request<MaskedConfig>("/api/config", undefined, 4000);
  }

  async saveConfig(payload: ConfigUpdatePayload): Promise<{ ok: boolean; config?: MaskedConfig; message: string }> {
    return this.request("/api/config", {
      method: "PUT",
      body: JSON.stringify(payload),
    }, 20000);
  }

  async testModel(payload: {
    provider: string;
    baseUrl: string;
    modelName: string;
    apiKey?: string;
  }): Promise<ConnectivityTestResult> {
    return this.request("/api/test/model", {
      method: "POST",
      body: JSON.stringify(payload),
    }, 20000);
  }

  async testWeCom(payload: {
    botId: string;
    secret?: string;
  }): Promise<ConnectivityTestResult> {
    return this.request("/api/test/wecom", {
      method: "POST",
      body: JSON.stringify(payload),
    }, 18000);
  }

  async scanTools(): Promise<ToolScanItem[]> {
    return this.request("/api/tools/scan", { method: "POST" }, 15000);
  }

  async fetchDshStatus(): Promise<DshBridgeStatus> {
    return this.request("/api/dsh/status", undefined, 5000);
  }

  async fetchDshCatalog(): Promise<import("@/types/chaobot").DshCatalog> {
    return this.request("/api/dsh/options", undefined, 15000);
  }

  async fetchDshSessions(): Promise<{
    ok: boolean;
    connected: boolean;
    sessions: DshSessionSummary[];
    archivedSessionIds?: string[];
    runningCount: number;
    error?: string;
  }> {
    return this.request("/api/dsh/sessions", undefined, 8000);
  }

  async fetchDshTranscript(sessionId: string): Promise<DshTranscriptResponse> {
    return this.request<DshTranscriptResponse>(
      `/api/dsh/sessions/${encodeURIComponent(sessionId)}/transcript`,
      undefined,
      70000
    );
  }

  async disconnectDsh(): Promise<{ ok: boolean; dshBridge: DshBridgeStatus }> {
    return this.request("/api/dsh/disconnect", { method: "POST" }, 5000);
  }

  async restartDaemon(): Promise<{ ok: boolean; message: string }> {
    return this.request("/api/daemon/restart", { method: "POST" }, 10000);
  }

  async fetchDaemonLogs(): Promise<string[]> {
    return this.request("/api/daemon/logs", undefined, 5000);
  }

  async sendChatMessage(
    sessionId: string,
    content: string,
    opts?: { worker?: WorkerKind; repoRoot?: string; forceDispatch?: boolean; dshOptions?: DshOptions }
  ): Promise<unknown> {
    return this.request(`/api/sessions/${encodeURIComponent(sessionId)}/messages`, {
      method: "POST",
      body: JSON.stringify({
        content,
        worker: opts?.worker,
        repoRoot: opts?.repoRoot,
        forceDispatch: opts?.forceDispatch,
        dshOptions: opts?.dshOptions,
      }),
    });
  }

  async dispatchTask(payload: {
    worker: WorkerKind;
    prompt: string;
    repoRoot?: string;
    isolateWorktree?: boolean;
    nativeSessionId?: string;
    dshOptions?: DshOptions;
  }): Promise<WorkerTask> {
    return this.request("/api/tasks", {
      method: "POST",
      body: JSON.stringify(payload),
    });
  }

  async controlTask(
    taskId: string,
    action: "pause" | "resume" | "cancel" | "retry" | "archive" | "unarchive" | "cleanup_worktree"
  ): Promise<WorkerTask> {
    return this.request(`/api/tasks/${encodeURIComponent(taskId)}/control`, {
      method: "POST",
      body: JSON.stringify({ action }),
    });
  }

  async submitApproval(
    approvalId: string,
    decision: "approved" | "rejected",
    note?: string
  ): Promise<{ ok: boolean }> {
    return this.request(`/api/approvals/${encodeURIComponent(approvalId)}/decision`, {
      method: "POST",
      body: JSON.stringify({ decision, note }),
    });
  }

  async createRoutine(payload: {
    name: string;
    description: string;
    cron: string;
    cronLabel: string;
    worker: WorkerKind;
    repoRoot: string;
  }): Promise<RoutineItem> {
    return this.request("/api/routines", {
      method: "POST",
      body: JSON.stringify(payload),
    });
  }

  async toggleRoutine(routineId: string, enabled: boolean): Promise<{ ok: boolean; routine?: RoutineItem }> {
    return this.request(`/api/routines/${encodeURIComponent(routineId)}/toggle`, {
      method: "POST",
      body: JSON.stringify({ enabled }),
    });
  }

  async runRoutine(routineId: string): Promise<{ ok: boolean }> {
    return this.request(`/api/routines/${encodeURIComponent(routineId)}/run`, {
      method: "POST",
    });
  }

  connectEvents(onEvent: (event: WsServerEvent) => void, onStatusChange?: (connected: boolean) => void): () => void {
    const wsUrl = this.baseUrl.replace(/^http/, "ws") + "/ws/events";
    if (!isLoopbackUrl(wsUrl)) {
      onStatusChange?.(false);
      return () => {};
    }

    let closed = false;
    let ws: WebSocket | null = null;
    let retryTimer: number | null = null;

    const open = () => {
      if (closed) return;
      try {
        ws = new WebSocket(wsUrl);
        ws.onopen = () => onStatusChange?.(true);
        ws.onmessage = (evt) => {
          try {
            const parsed = JSON.parse(String(evt.data)) as WsServerEvent;
            onEvent(parsed);
          } catch {
            // Ignore malformed frame
          }
        };
        ws.onclose = () => {
          onStatusChange?.(false);
          if (!closed) {
            retryTimer = window.setTimeout(open, 8000);
          }
        };
        ws.onerror = () => {
          ws?.close();
        };
      } catch {
        onStatusChange?.(false);
      }
    };

    open();

    return () => {
      closed = true;
      if (retryTimer !== null) window.clearTimeout(retryTimer);
      ws?.close();
    };
  }
}

export const apiClient = new ZeroClawApiClient();
