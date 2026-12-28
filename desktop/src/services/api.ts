import type { DshOptions } from "@/types/chaobot";
import { isLoopbackUrl, isTauriDesktop } from "@/services/platform";
import type {
  BootstrapResponse,
  HistoryCursor,
  HistoryPage,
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

export class ApiError extends Error {
  readonly kind: "http" | "timeout" | "network";
  readonly status?: number;
  readonly detail?: string;

  constructor(
    kind: "http" | "timeout" | "network",
    message: string,
    status?: number,
    detail?: string
  ) {
    super(message);
    this.name = "ApiError";
    this.kind = kind;
    this.status = status;
    this.detail = detail;
  }
}

export interface ChatMessageApiResponse {
  ok?: boolean;
  intercepted?: boolean;
  message?: string;
  task?: WorkerTask;
}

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
        let detail: string | undefined;
        try {
          const body = (await res.json()) as { message?: string; error?: string };
          detail = body.message?.trim() || body.error?.trim() || undefined;
        } catch {
          detail = undefined;
        }
        throw new ApiError(
          "http",
          detail ?? `服务响应异常 (${res.status})`,
          res.status,
          detail
        );
      }
      return (await res.json()) as T;
    } catch (err) {
      if (err instanceof ApiError) throw err;
      if (err instanceof DOMException && err.name === "AbortError") {
        throw new ApiError("timeout", "请求超时，请先核对当前状态，避免重复派单。");
      }
      throw new ApiError("network", "无法连接本机后端，请检查连接后重试。");
    } finally {
      window.clearTimeout(timeout);
    }
  }

  async fetchHealth(): Promise<HealthSnapshot> {
    return this.request<HealthSnapshot>("/api/health", undefined, 3000);
  }

  fetchEarlier(id: string, cursor: HistoryCursor) {
    const query = new URLSearchParams({ offset: String(cursor.offset), beforeId: cursor.beforeId });
    return this.request<HistoryPage>(`/api/sessions/${encodeURIComponent(id)}/messages?${query}`);
  }

  fetchDiff(id: string) {
    return this.request<Pick<WorkerTask, "id" | "updatedAt" | "attemptId" | "diffPatch">>(
      `/api/tasks/${encodeURIComponent(id)}/diff`
    );
  }

  async fetchBootstrap(sessionId = "chaobot"): Promise<BootstrapResponse> {
    return this.request<BootstrapResponse>(
      `/api/bootstrap?history=recent&sessionId=${encodeURIComponent(sessionId)}`, undefined, 6000
    );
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
  ): Promise<ChatMessageApiResponse> {
    return this.request<ChatMessageApiResponse>(`/api/sessions/${encodeURIComponent(sessionId)}/messages`, {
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
    action: "pause" | "resume" | "cancel" | "retry" | "archive" | "unarchive" | "cleanup_worktree" | "acknowledge",
    attemptId?: string
  ): Promise<WorkerTask> {
    return this.request(`/api/tasks/${encodeURIComponent(taskId)}/control`, {
      method: "POST",
      body: JSON.stringify({ action, attemptId }),
    });
  }

  async submitApproval(
    approvalId: string,
    decision: "approved" | "rejected",
    note?: string
  ): Promise<{ ok: boolean; alreadyResolved?: boolean }> {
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

  connectEvents(onEvent: (event: WsServerEvent) => void, sessionId: string) {
    const wsUrl = this.baseUrl.replace(/^http/, "ws") + "/ws/events?history=recent";
    if (!isLoopbackUrl(wsUrl)) throw new Error("仅支持本机连接");
    let closed = false;
    let ws: WebSocket | null = null;
    let retryTimer: number | null = null;
    let retryMs = 250;

    const retry = () => {
      if (closed) return;
      retryTimer = window.setTimeout(open, retryMs);
      retryMs = Math.min(8000, retryMs * 2);
    };

    const open = () => {
      if (closed) return;
      try {
        const requested = sessionId;
        ws = new WebSocket(wsUrl + "&sessionId=" + encodeURIComponent(requested));
        ws.onopen = () => {
          if (!closed && sessionId !== requested) selectSession(sessionId);
        };
        ws.onmessage = (evt) => {
          if (closed) return;
          try {
            const parsed = JSON.parse(String(evt.data)) as WsServerEvent;
            if (parsed.type === "execution_snapshot") retryMs = 250;
            onEvent(parsed);
          } catch {
            // Ignore malformed frame
          }
        };
        ws.onclose = retry;
        ws.onerror = () => {
          ws?.close();
        };
      } catch {
        retry();
      }
    };

    function selectSession(id: string) {
      sessionId = id;
      if (ws?.readyState === WebSocket.OPEN) {
        ws.send(JSON.stringify({ type: "select_session", sessionId }));
      }
    }

    open();
    return {
      selectSession,
      close() {
        closed = true;
        if (retryTimer !== null) window.clearTimeout(retryTimer);
        ws?.close();
      },
    };
  }
}

export const apiClient = new ZeroClawApiClient();
