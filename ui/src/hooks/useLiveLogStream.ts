import { useCallback, useEffect, useRef, useState } from "react";
import { clearBoardLogs, formatErrorMessage, getBoardLogs, onLogBatch } from "../api/tauri";
import type { LogEntryDto } from "../types/domain";

const INITIAL_FETCH_LINES = 500;
const DEFAULT_MAX_LINES = 3000;

function mergeEntriesBounded(
  existing: LogEntryDto[],
  incoming: LogEntryDto[],
  maxLines: number,
): LogEntryDto[] {
  if (incoming.length === 0) return existing;
  const limit = Math.max(100, maxLines);

  // Fast path: incoming entries are strictly newer than existing tail
  const lastSeq = existing.length > 0 ? existing[existing.length - 1].seq : -1;
  let strictlyIncreasing = true;
  let prev = lastSeq;
  for (let i = 0; i < incoming.length; i++) {
    if (incoming[i].seq <= prev) {
      strictlyIncreasing = false;
      break;
    }
    prev = incoming[i].seq;
  }

  let merged: LogEntryDto[];
  if (strictlyIncreasing) {
    merged = existing.length === 0 ? incoming.slice() : existing.concat(incoming);
  } else {
    const bySeq = new Map<number, LogEntryDto>();
    for (const item of existing) {
      bySeq.set(item.seq, item);
    }
    for (const item of incoming) {
      bySeq.set(item.seq, item);
    }
    merged = Array.from(bySeq.values()).sort((a, b) => a.seq - b.seq);
  }

  if (merged.length > limit) {
    return merged.slice(merged.length - limit);
  }
  return merged;
}

export function useLiveLogStream(
  boardId: string | null,
  maxLines: number = DEFAULT_MAX_LINES,
) {
  const [entries, setEntries] = useState<LogEntryDto[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const maxLinesRef = useRef(maxLines);
  maxLinesRef.current = maxLines;

  // Trim existing array if maxLines shrinks in settings
  useEffect(() => {
    setEntries((prev) => {
      const limit = Math.max(100, maxLines);
      return prev.length > limit ? prev.slice(prev.length - limit) : prev;
    });
  }, [maxLines]);

  useEffect(() => {
    if (!boardId) {
      setEntries([]);
      setError(null);
      setLoading(false);
      return;
    }

    let active = true;
    const currentBoardId = boardId;
    setLoading(true);
    setError(null);
    setEntries([]);

    // Buffer batches that arrive while initial snapshot is loading
    let initialLoaded = false;
    let pendingBatches: LogEntryDto[] = [];

    const unlistenPromise = onLogBatch((payload) => {
      if (!active || payload.boardId !== currentBoardId || payload.entries.length === 0) {
        return;
      }
      if (!initialLoaded) {
        pendingBatches = mergeEntriesBounded(
          pendingBatches,
          payload.entries,
          maxLinesRef.current,
        );
        return;
      }
      setEntries((prev) => mergeEntriesBounded(prev, payload.entries, maxLinesRef.current));
    });

    void getBoardLogs(currentBoardId, INITIAL_FETCH_LINES)
      .then((res) => {
        if (!active) return;
        initialLoaded = true;
        const combined = mergeEntriesBounded(
          res.entries,
          pendingBatches,
          maxLinesRef.current,
        );
        pendingBatches = [];
        setEntries(combined);
      })
      .catch((err) => {
        if (!active) return;
        initialLoaded = true;
        pendingBatches = [];
        setError(formatErrorMessage(err));
      })
      .finally(() => {
        if (active) setLoading(false);
      });

    return () => {
      active = false;
      void unlistenPromise.then((unlisten) => unlisten());
    };
  }, [boardId]);

  const clearLogs = useCallback(async () => {
    if (!boardId) return;
    try {
      await clearBoardLogs(boardId);
      setEntries([]);
      setError(null);
    } catch (err) {
      setError(formatErrorMessage(err));
    }
  }, [boardId]);

  return {
    entries,
    loading,
    error,
    clearLogs,
  };
}
