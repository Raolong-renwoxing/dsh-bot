import type {
  DshSessionSummary,
  DshWorkspaceInfo,
  TaskStatus,
  WorkerTask,
  WorkerKind,
} from "@/types/chaobot";

export const WORKSPACE_KEY_PREFIX = "ws:";
export const DSH_SESSION_KEY_PREFIX = "dsh:";

export type WorkspaceSessionItem =
  | {
      kind: "task";
      id: string;
      nativeSessionId?: string;
      title: string;
      status: TaskStatus;
      updatedAt: string;
      task: WorkerTask;
    }
  | {
      kind: "dsh_session";
      id: string;
      nativeSessionId: string;
      title: string;
      active: boolean;
      updatedAt?: string;
      dshSession: DshSessionSummary;
    };

export interface WorkspaceWorker {
  key: string;
  name: string;
  displayName: string;
  path: string;
  sessions: WorkspaceSessionItem[];
  worker: WorkerKind;
  runningCount: number;
  waitingInputCount: number;
  waitingApprovalCount: number;
  unread: boolean;
  latestUpdatedAt?: string;
}

export interface WorkspaceContext {
  workspace?: WorkspaceWorker;
  sessionItem?: WorkspaceSessionItem;
  isNewSession: boolean;
}

export function normalizeWorkspacePath(raw: string): string {
  const trimmed = raw.trim().replace(/\\/g, "/");
  if (!trimmed) return "";
  const stripped = /^[a-zA-Z]:\/+$/.test(trimmed)
    ? `${trimmed[0].toLowerCase()}:/`
    : trimmed === "/"
    ? "/"
    : trimmed.replace(/\/+$/, "");
  return /^[a-zA-Z]:/.test(stripped) ? stripped.toLowerCase() : stripped;
}

export function getWorkspaceBasename(raw: string): string {
  const trimmed = raw.trim().replace(/[\\/]+$/, "");
  const parts = trimmed.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? raw.trim();
}

export function isWorkspaceSessionId(id: string): boolean {
  return id.startsWith(WORKSPACE_KEY_PREFIX);
}

export function isDshSessionId(id: string): boolean {
  return id.startsWith(DSH_SESSION_KEY_PREFIX);
}

function toTimestamp(iso?: string): number {
  if (!iso) return 0;
  const parsed = Date.parse(iso);
  return Number.isNaN(parsed) ? 0 : parsed;
}

function sessionPriority(item: WorkspaceSessionItem): number {
  if (item.kind === "task") {
    if (item.task?.needsReview) return 5;
    if (item.status === "waiting_approval") return 4;
    if (item.status === "waiting_input") return 3;
    if (item.status === "running" || item.status === "queued") return 2;
    return 1;
  }
  return item.active ? 2 : 1;
}

function compareSessions(a: WorkspaceSessionItem, b: WorkspaceSessionItem): number {
  const pDiff = sessionPriority(b) - sessionPriority(a);
  if (pDiff !== 0) return pDiff;
  const tDiff = toTimestamp(b.updatedAt) - toTimestamp(a.updatedAt);
  if (tDiff !== 0) return tDiff;
  return (b.updatedAt ?? "").localeCompare(a.updatedAt ?? "");
}

function isSessionRunning(item: WorkspaceSessionItem): boolean {
  return item.kind === "task"
    ? item.status === "running" || item.status === "queued"
    : item.active;
}

function isTerminalTaskStatus(status: TaskStatus): boolean {
  return status === "completed" || status === "failed" || status === "cancelled";
}

function taskPriority(task: WorkerTask): number {
  if (task.needsReview) return 5;
  if (task.status === "waiting_approval") return 4;
  if (task.status === "waiting_input") return 3;
  if (task.status === "running" || task.status === "queued") return 2;
  return 1;
}

function isPreferredTask(candidate: WorkerTask, current: WorkerTask): boolean {
  const pDiff = taskPriority(candidate) - taskPriority(current);
  if (pDiff !== 0) return pDiff > 0;
  const tDiff = toTimestamp(candidate.updatedAt) - toTimestamp(current.updatedAt);
  if (tDiff !== 0) return tDiff > 0;
  return candidate.updatedAt.localeCompare(current.updatedAt) > 0;
}

export interface BuildWorkspaceWorkersOptions {
  dshConnected?: boolean;
  dshSessionsLoaded?: boolean;
}

export function buildWorkspaceWorkers(
  workspaces: DshWorkspaceInfo[],
  dshSessions: DshSessionSummary[],
  tasks: WorkerTask[],
  defaultRepoRoot: string,
  archivedIds: string[] = [],
  options?: BuildWorkspaceWorkersOptions
): WorkspaceWorker[] {
  const buckets = new Map<string, WorkspaceWorker>();
  const syncedWorkspacePaths = new Set<string>();

  const ensureBucket = (rawPath: string, explicitName?: string, worker: WorkerKind = "dsh"): WorkspaceWorker | undefined => {
    const candidatePath = rawPath.trim() || defaultRepoRoot.trim();
    const norm = normalizeWorkspacePath(candidatePath);
    if (!norm) return undefined;

    const key = worker + ":" + norm;
    const existing = buckets.get(key);
    if (existing) {
      if (!existing.name && explicitName?.trim()) {
        existing.name = explicitName.trim();
      }
      return existing;
    }

    const name = explicitName?.trim() || getWorkspaceBasename(candidatePath) || candidatePath;
    const bucket: WorkspaceWorker = {
      key: `${WORKSPACE_KEY_PREFIX}${key}`,
      name,
      displayName: name,
      path: candidatePath.replace(/[\\/]+$/, "") || candidatePath,
      sessions: [],
      worker,
      runningCount: 0,
      waitingInputCount: 0,
      waitingApprovalCount: 0,
      unread: false,
    };
    buckets.set(key, bucket);
    return bucket;
  };

  for (const ws of workspaces) {
    const norm = normalizeWorkspacePath(ws.path);
    if (norm) syncedWorkspacePaths.add(norm);
    ensureBucket(ws.path, ws.name);
  }

  const hidden = new Set(archivedIds);
  const liveDshById = new Map<string, DshSessionSummary>();
  for (const session of dshSessions) {
    if (!session.isSubagent && !hidden.has(session.id)) {
      liveDshById.set(session.id, session);
    }
  }

  const pruneStaleDshTasks = Boolean(options?.dshConnected && options?.dshSessionsLoaded);
  const canonicalTaskByNativeId = new Map<string, WorkerTask>();
  const standaloneTasks: WorkerTask[] = [];

  for (const task of tasks) {
    if (task.archived) continue;
    if (task.worker === "dsh" && task.nativeSessionId) {
      if (hidden.has(task.nativeSessionId)) continue;
      if (
        pruneStaleDshTasks &&
        !task.needsReview &&
        isTerminalTaskStatus(task.status) &&
        !liveDshById.has(task.nativeSessionId)
      ) {
        continue;
      }
      const existing = canonicalTaskByNativeId.get(task.nativeSessionId);
      if (!existing || isPreferredTask(task, existing)) {
        canonicalTaskByNativeId.set(task.nativeSessionId, task);
      }
      continue;
    }
    standaloneTasks.push(task);
  }

  const boundNativeIds = new Set<string>();
  const selectedTasks = [...canonicalTaskByNativeId.values(), ...standaloneTasks];
  for (const task of selectedTasks) {
    const liveSession =
      task.worker === "dsh" && task.nativeSessionId
        ? liveDshById.get(task.nativeSessionId)
        : undefined;
    if (task.worker === "dsh" && task.nativeSessionId) {
      boundNativeIds.add(task.nativeSessionId);
    }
    const bucket = ensureBucket(
      liveSession?.cwd || task.repoRoot || task.workingDir,
      task.projectName,
      task.worker
    );
    if (!bucket) continue;
    const liveTitle = liveSession?.title?.trim();
    const resolvedTitle =
      liveTitle && liveTitle !== "新对话" ? liveTitle : task.title;
    bucket.sessions.push({
      kind: "task",
      id: task.id,
      nativeSessionId: task.nativeSessionId,
      title: resolvedTitle,
      status: task.status,
      updatedAt:
        liveSession?.updatedAt && toTimestamp(liveSession.updatedAt) > toTimestamp(task.updatedAt)
          ? liveSession.updatedAt
          : task.updatedAt,
      task,
    });
  }

  for (const session of dshSessions) {
    if (hidden.has(session.id) || session.isSubagent || boundNativeIds.has(session.id)) continue;
    const sessionCwdNorm = normalizeWorkspacePath(session.cwd ?? "");
    if (
      !session.active &&
      session.title.trim() === "新对话" &&
      syncedWorkspacePaths.size > 0 &&
      !syncedWorkspacePaths.has(sessionCwdNorm)
    ) {
      continue;
    }
    const bucket = ensureBucket(session.cwd ?? defaultRepoRoot);
    if (!bucket) continue;
    bucket.sessions.push({
      kind: "dsh_session",
      id: `${DSH_SESSION_KEY_PREFIX}${session.id}`,
      nativeSessionId: session.id,
      title: session.title,
      active: session.active,
      updatedAt: session.updatedAt,
      dshSession: session,
    });
  }

  const result = Array.from(buckets.values()).map((bucket) => {
    bucket.sessions.sort(compareSessions);
    let runningCount = 0;
    let waitingInputCount = 0;
    let waitingApprovalCount = 0;
    let unread = false;
    let latestUpdatedAt: string | undefined;
    let latestTs = 0;

    for (const item of bucket.sessions) {
      if (item.kind === "task" && item.status === "waiting_approval") {
        waitingApprovalCount += 1;
      }
      if (item.kind === "task" && item.status === "waiting_input") {
        waitingInputCount += 1;
      }
      if (isSessionRunning(item)) {
        runningCount += 1;
      }
      if (item.kind === "task" && item.task.unread) {
        unread = true;
      }
      const ts = toTimestamp(item.updatedAt);
      if (item.updatedAt && (ts > latestTs || (!latestUpdatedAt && ts === 0))) {
        latestTs = ts;
        latestUpdatedAt = item.updatedAt;
      }
    }

    return {
      ...bucket,
      runningCount,
      waitingInputCount,
      waitingApprovalCount,
      unread,
      latestUpdatedAt,
    };
  });

  disambiguateWorkspaceNames(result);

  result.sort((a, b) => {
    const waitDiff =
      (b.waitingApprovalCount + b.waitingInputCount > 0 ? 1 : 0) -
      (a.waitingApprovalCount + a.waitingInputCount > 0 ? 1 : 0);
    if (waitDiff !== 0) return waitDiff;
    const runDiff = (b.runningCount > 0 ? 1 : 0) - (a.runningCount > 0 ? 1 : 0);
    if (runDiff !== 0) return runDiff;
    const timeDiff = toTimestamp(b.latestUpdatedAt) - toTimestamp(a.latestUpdatedAt);
    if (timeDiff !== 0) return timeDiff;
    return a.displayName.localeCompare(b.displayName);
  });

  return result;
}

function disambiguateWorkspaceNames(workers: WorkspaceWorker[]) {
  const nameGroups = new Map<string, WorkspaceWorker[]>();
  for (const w of workers) {
    const key = w.name.toLowerCase();
    const list = nameGroups.get(key) ?? [];
    list.push(w);
    nameGroups.set(key, list);
  }
  for (const group of nameGroups.values()) {
    if (group.length < 2) continue;
    const splitParts = group.map((w) =>
      w.path.replace(/\\/g, "/").split("/").filter(Boolean)
    );
    for (let i = 0; i < group.length; i++) {
      const parts = splitParts[i];
      let suffix = group[i].name;
      for (let depth = 2; depth <= parts.length; depth++) {
        const candidate = parts.slice(-depth).join("/");
        const collision = splitParts.some(
          (other, j) => j !== i && other.slice(-depth).join("/").toLowerCase() === candidate.toLowerCase()
        );
        suffix = candidate;
        if (!collision) break;
      }
      group[i].displayName = suffix;
    }
  }
}

export function getPreferredWorkspaceSessionId(worker: WorkspaceWorker): string {
  return worker.sessions[0]?.id ?? worker.key;
}

export function resolveWorkspaceContext(
  activeSessionId: string,
  workers: WorkspaceWorker[],
  allTasks?: WorkerTask[]
): WorkspaceContext {
  if (!activeSessionId || activeSessionId === "chaobot") {
    return { isNewSession: false };
  }

  if (isWorkspaceSessionId(activeSessionId)) {
    const workspace = workers.find((w) => w.key === activeSessionId);
    return { workspace, isNewSession: Boolean(workspace) };
  }

  for (const workspace of workers) {
    const sessionItem = workspace.sessions.find((item) => item.id === activeSessionId);
    if (sessionItem) {
      return { workspace, sessionItem, isNewSession: false };
    }
  }

  const fallbackTask = allTasks?.find((t) => t.id === activeSessionId);
  if (fallbackTask) {
    const targetNorm = normalizeWorkspacePath(fallbackTask.repoRoot || fallbackTask.workingDir);
    const matchedWorkspace =
      workers.find((w) => normalizeWorkspacePath(w.path) === targetNorm) ?? {
        key: `${WORKSPACE_KEY_PREFIX}${fallbackTask.worker}:${targetNorm || fallbackTask.id}`,
        name: fallbackTask.projectName || getWorkspaceBasename(fallbackTask.repoRoot || fallbackTask.workingDir) || "工作区",
        displayName:
          fallbackTask.projectName || getWorkspaceBasename(fallbackTask.repoRoot || fallbackTask.workingDir) || "工作区",
        path: fallbackTask.repoRoot || fallbackTask.workingDir,
        sessions: [],
        worker: fallbackTask.worker,
        runningCount: 0,
        waitingInputCount: 0,
        waitingApprovalCount: 0,
        unread: false,
      };
    return {
      workspace: matchedWorkspace,
      sessionItem: {
        kind: "task",
        id: fallbackTask.id,
        nativeSessionId: fallbackTask.nativeSessionId,
        title: fallbackTask.title,
        status: fallbackTask.status,
        updatedAt: fallbackTask.updatedAt,
        task: fallbackTask,
      },
      isNewSession: false,
    };
  }

  return { isNewSession: false };
}
