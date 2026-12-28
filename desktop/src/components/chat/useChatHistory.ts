import { useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { apiClient, ApiError } from "@/services/api";
import type { ChatMessage, HistoryCursor, WorkerTask } from "@/types/chaobot";

export function useChatHistory(
  id: string, base: HistoryCursor | undefined, latest: ChatMessage[] | undefined,
  container: RefObject<HTMLDivElement | null>, pinned: { current: boolean }
) {
  const [page, setPage] = useState<{
    older: ChatMessage[];
    cursor: HistoryCursor | null;
    status: "idle" | "loading" | "retry" | "stale";
  }>({ older: [], cursor: base ?? null, status: "idle" });
  const generation = useRef(0);
  const anchor = useRef<number | null>(null);
  // A matching reconnect keeps the same cursor. A gap or session switch invalidates older pages.
  useLayoutEffect(() => {
    setPage({ older: [], cursor: base ?? null, status: "idle" });
    anchor.current = null;
    return () => { generation.current++; };
  }, [id, base]);

  useLayoutEffect(() => {
    const node = container.current;
    if (node && anchor.current !== null) node.scrollTop += node.scrollHeight - anchor.current;
    anchor.current = null;
  }, [page.older, container]);

  async function loadEarlier() {
    if (!page.cursor || page.status === "loading") return;
    const request = ++generation.current;
    setPage({ ...page, status: "loading" });
    try {
      const result = await apiClient.fetchEarlier(id, page.cursor);
      if (request !== generation.current) return;
      pinned.current = false;
      anchor.current = container.current?.scrollHeight ?? null;
      setPage({ older: [...result.messages, ...page.older], cursor: result.cursor, status: "idle" });
    } catch (error) {
      if (request !== generation.current) return;
      const stale = error instanceof ApiError && (error.status === 409 || error.status === 404);
      setPage({ ...page, status: stale ? "stale" : "retry" });
    }
  }

  const messages = useMemo(() => page.older.length
    ? page.older.concat(latest ?? []) : latest ?? [], [page.older, latest]);
  return { messages, hasEarlier: !!page.cursor, status: page.status, loadEarlier };
}

export function useTaskDiff(task?: WorkerTask) {
  const [result, setResult] = useState<{ task: WorkerTask; text?: string; failed?: boolean }>();
  const [retry, setRetry] = useState(0);
  useLayoutEffect(() => {
    setResult(undefined);
    if (!task?.diffDeferred) return;
    let current = true;
    apiClient.fetchDiff(task.id).then((diff) => {
      if (!current) return;
      if (diff.id !== task.id || diff.updatedAt !== task.updatedAt ||
          (diff.attemptId ?? "") !== (task.attemptId ?? "")) {
        setResult({ task, failed: true });
      } else {
        setResult({ task, text: diff.diffPatch });
      }
    }).catch(() => { if (current) setResult({ task, failed: true }); });
    return () => { current = false; };
  }, [task, retry]);
  const match = result?.task === task ? result : undefined;
  return {
    text: task?.diffPatch ?? match?.text,
    loading: task?.diffDeferred && !match,
    failed: match?.failed,
    retry: () => setRetry((value) => value + 1),
  };
}