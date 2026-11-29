// Chat state lives above the routes, so a running turn keeps streaming while the user looks at
// the inbox or the console.
//
// The conversation itself lives on the server, per user: a turn keeps running when the browser
// goes away (logout, reload, another person approving in the same browser), and every turn
// keeps its full event log. After a login the chat is rebuilt from that log, and a turn that is
// still running is followed live again.

import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode } from 'react';

import { useI18n } from '@/context/i18n';
import { useLive } from '@/context/live';
import { useSession } from '@/context/session';
import { api, ApiError, followTurn, streamChat } from '@/lib/api';
import { applyEvent, newTurn, restoreTurn, type Turn } from '@/lib/timeline';
import type { ChatEvent, StoredTurn } from '@/lib/types';
import { errorMessage } from '@/lib/utils';

interface Chat {
  turns: Turn[];
  busy: boolean;
  send: (message: string) => Promise<Turn | null>;
  cancel: () => void;
  clear: () => Promise<void>;
}

const Ctx = createContext<Chat | null>(null);

export function ChatProvider({ children }: { children: ReactNode }) {
  const { me, status } = useSession();
  const { subscribe } = useLive();
  const { t } = useI18n();
  const [turns, setTurns] = useState<Turn[]>([]);
  const [busy, setBusy] = useState(false);
  const abort = useRef<AbortController | null>(null);
  /** The server's id of the turn this browser is streaming (for cancel). */
  const running = useRef<string | null>(null);
  const counter = useRef(0);
  const user = me?.user;
  const sessionKey = `${user ?? ''}|${me?.impersonated_by ?? ''}`;

  const update = useCallback((id: string, f: (t: Turn) => Turn) => {
    setTurns((ts) => ts.map((x) => (x.id === id ? f(x) : x)));
  }, []);

  const fail = useCallback(
    (turn: Turn, e: unknown): Turn => {
      const msg = e instanceof ApiError && e.status === 409 ? t('chat.busy') : t('chat.failed', { error: errorMessage(e) });
      const failed = applyEvent(applyEvent(turn, { type: 'error', message: msg }), { type: 'done', answer: '', run_id: '', eur: 0 });
      return { ...failed, status: 'error' };
    },
    [t],
  );

  /** Follow a turn that runs on the server (started before a reload or a logout). */
  const attach = useCallback(
    async (stored: StoredTurn) => {
      const ctrl = new AbortController();
      abort.current = ctrl;
      running.current = stored.id;
      setBusy(true);
      try {
        // The stream replays the turn from its first event, so start from an empty turn.
        await followTurn(stored.id, { signal: ctrl.signal, onEvent: (e) => update(stored.id, (x) => applyEvent(x, e)) });
      } catch (e) {
        if (!ctrl.signal.aborted) update(stored.id, (x) => fail(x, e));
      } finally {
        if (abort.current === ctrl) {
          abort.current = null;
          running.current = null;
          setBusy(false);
        }
      }
    },
    [fail, update],
  );

  // New user (login, test-as): rebuild the conversation from the server.
  useEffect(() => {
    abort.current?.abort();
    abort.current = null;
    running.current = null;
    setTurns([]);
    setBusy(false);
    if (status !== 'authenticated') return;
    let cancelled = false;
    api
      .history()
      .then(({ messages, turns: stored }) => {
        if (cancelled) return;
        if (stored) {
          const live = stored.find((s) => s.status === 'running');
          const restored = stored.map((s) => (s === live ? newTurn(s.id, s.question, s.started_ms || undefined) : restoreTurn(s)));
          setTurns((cur) => (cur.length === 0 ? restored : cur));
          if (live) void attach(live);
          return;
        }
        // Older servers: text only.
        const restored: Turn[] = [];
        for (const m of messages) {
          if (m.role === 'user') {
            restored.push({ ...newTurn(`h${counter.current++}`, m.text), status: 'done', restored: true, startedAt: undefined });
          } else {
            const last = restored[restored.length - 1];
            if (last && !last.answer) last.answer = m.text;
          }
        }
        setTurns((cur) => (cur.length === 0 ? restored : cur));
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [sessionKey, status, attach]);

  // Approval decisions may also arrive on the live stream; keep the cards in sync.
  useEffect(
    () =>
      subscribe((e) => {
        if (e.type !== 'approval_decided') return;
        setTurns((ts) => ts.map((turn) => applyEvent(turn, e as ChatEvent)));
      }),
    [subscribe],
  );

  const send = useCallback(
    async (message: string) => {
      const text = message.trim();
      if (!text || busy) return null;
      const id = `t${Date.now()}-${counter.current++}`;
      let turn = newTurn(id, text);
      setTurns((ts) => [...ts, turn]);
      setBusy(true);
      const ctrl = new AbortController();
      abort.current = ctrl;
      try {
        await streamChat(text, {
          signal: ctrl.signal,
          onTurn: (serverId) => {
            running.current = serverId;
          },
          onEvent: (e) => {
            turn = applyEvent(turn, e);
            const snapshot = turn;
            update(id, () => snapshot);
          },
        });
        if (turn.status === 'streaming') {
          turn = { ...turn, status: 'done' };
          const snapshot = turn;
          update(id, () => snapshot);
        }
      } catch (e) {
        turn = ctrl.signal.aborted ? { ...turn, status: 'done' } : fail(turn, e);
        const snapshot = turn;
        update(id, () => snapshot);
      } finally {
        if (abort.current === ctrl) {
          abort.current = null;
          running.current = null;
          setBusy(false);
        }
      }
      return turn;
    },
    [busy, fail, update],
  );

  // Stop the turn on the server (its open approval requests are withdrawn); the stream then
  // delivers the closing events. If the server has nothing to stop, just stop listening.
  const cancel = useCallback(() => {
    const id = running.current;
    if (!id) {
      abort.current?.abort();
      return;
    }
    api.cancelTurn(id).catch(() => abort.current?.abort());
  }, []);

  const clear = useCallback(async () => {
    abort.current?.abort();
    try {
      await api.clearHistory();
    } finally {
      setTurns([]);
    }
  }, []);

  const value = useMemo(() => ({ turns, busy, send, cancel, clear }), [turns, busy, send, cancel, clear]);
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useChat(): Chat {
  const c = useContext(Ctx);
  if (!c) throw new Error('useChat outside ChatProvider');
  return c;
}
