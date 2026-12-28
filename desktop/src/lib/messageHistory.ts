import type { ChatMessage, HistoryCursor, HistoryPage } from "@/types/chaobot";

export interface MessageHistory {
  historySessionId?: string;
  messages: Record<string, ChatMessage[]>;
  historyCursors?: Record<string, HistoryCursor>;
}

const LIVE_LIMIT = 100;
const TAIL_SIZE = 50;

export function sessionHistory(id: string, page: HistoryPage): MessageHistory {
  return {
    historySessionId: id,
    messages: { [id]: page.messages },
    historyCursors: page.cursor ? { [id]: page.cursor } : {},
  };
}

export function appendLive(history: MessageHistory, message: ChatMessage): MessageHistory {
  const id = message.sessionId;
  if (history.historySessionId && history.historySessionId !== id) return history;
  const current = history.messages[id] ?? [];
  if (current.some(m => m.id === message.id)) return history;
  const messages = [...current, message];
  // Trim only a scoped stream with authoritative, append-only offsets.
  if (history.historySessionId && messages.length > LIVE_LIMIT) {
    const tail = messages.slice(-TAIL_SIZE);
    const offset = (history.historyCursors?.[id]?.offset ?? 0) + messages.length - tail.length;
    return sessionHistory(id, { messages: tail, cursor: { offset, beforeId: tail[0].id } });
  }
  return { ...history, messages: { ...history.messages, [id]: messages } };
}

// A matched overlap keeps the original cursor identity, including any pages
// explicitly opened in the canvas. Gaps and replaced histories start fresh.
export function resumeHistory(previous: MessageHistory, snapshot: MessageHistory): MessageHistory {
  const { historySessionId: id, historyCursors, messages } = snapshot;
  const fresh = { historySessionId: id, historyCursors, messages };
  if (!id || previous.historySessionId !== id) return fresh;
  const current = previous.messages[id];
  const next = messages[id];
  const start = (historyCursors?.[id]?.offset ?? 0) - (previous.historyCursors?.[id]?.offset ?? 0);
  if (!current || !next || start < 0 || start >= current.length ||
      start + next.length < current.length || start + next.length > LIVE_LIMIT) return fresh;
  if (!current.slice(start).every((message, i) => message.id === next[i].id)) return fresh;
  return { ...previous, messages: { [id]: [...current.slice(0, start), ...next] } };
}
