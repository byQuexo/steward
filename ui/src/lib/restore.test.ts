import { describe, expect, it } from 'vitest';

import { restoreTurn } from './timeline';
import type { ChatEvent, StoredTurn } from './types';
import { isSafeImageSrc } from './utils';

const stored = (events: ChatEvent[], status: StoredTurn['status'] = 'done'): StoredTurn => ({
  id: 'turn-1',
  question: 'Set deal d-1007 to 80,000 euros',
  status,
  started_ms: 1_700_000_000_000,
  events,
});

describe('restoreTurn', () => {
  it('rebuilds a turn after logout and login exactly as it was shown live', () => {
    const turn = restoreTurn(
      stored([
        { type: 'tool_call', id: 'c1', tool: 'crm.update_deal', args: { deal_id: 'd-1007', amount: 80000 }, agent: 'acme-bot' },
        { type: 'decision', tool: 'crm.update_deal', effect: 'require_approval', rule: 'big-deals-need-approval', agent: 'acme-bot' },
        { type: 'approval_pending', approval_id: 'a1', tool: 'tool:crm.update_deal', rule: 'big-deals-need-approval', approvers: ['sara'], args: {}, awaiting: 'approvers' },
        { type: 'approval_decided', approval_id: 'a1', status: 'approved', votes: [{ user: 'sara', approve: true, reason: null }] },
        { type: 'tool_result', id: 'c1', tool: 'crm.update_deal', ok: true, preview: '{"amount":80000}' },
        { type: 'done', answer: 'Done: d-1007 is at 80,000 euros.', run_id: 'r1', eur: 0 },
      ]),
    );
    expect(turn.status).toBe('done');
    expect(turn.restored).toBe(false);
    expect(turn.answer).toBe('Done: d-1007 is at 80,000 euros.');
    expect(turn.startedAt).toBe(1_700_000_000_000);
    const approval = turn.items.find((x) => x.kind === 'approval');
    expect(approval).toMatchObject({ status: 'approved', approvers: ['sara'] });
    expect(turn.items.find((x) => x.kind === 'tool')).toMatchObject({ result: { ok: true } });
  });

  it('never shows a waiting card on a finished turn', () => {
    const turn = restoreTurn(
      stored([
        { type: 'approval_pending', approval_id: 'a1', tool: 'tool:ticket.close', rule: 'confirm-writes', approvers: ['ivo'], args: {}, awaiting: 'requester', confirmation: true },
        { type: 'error', message: 'Cancelled.' },
        { type: 'done', answer: '', run_id: '', eur: 0 },
      ]),
    );
    expect(turn.items.find((x) => x.kind === 'approval')).toMatchObject({ status: 'expired' });
  });

  it('marks a turn without events as restored and closes a failed one', () => {
    expect(restoreTurn(stored([])).restored).toBe(true);
    expect(restoreTurn(stored([{ type: 'error', message: 'boom' }], 'error')).status).toBe('error');
  });
});

describe('isSafeImageSrc', () => {
  it('allows only Steward document pages', () => {
    expect(isSafeImageSrc('/api/docs/pages/it-vpn-setup/2.png')).toBe(true);
    expect(isSafeImageSrc('https://evil.example/?d=secret')).toBe(false);
    expect(isSafeImageSrc('//evil.example/x.png')).toBe(false);
    expect(isSafeImageSrc('/api/docs/pages/../../api/memory')).toBe(false);
    expect(isSafeImageSrc('data:image/png;base64,AAAA')).toBe(false);
    expect(isSafeImageSrc(undefined)).toBe(false);
  });
});
