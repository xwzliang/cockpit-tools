import assert from 'node:assert/strict';
import test from 'node:test';
import type { Account } from '../types/account';
import type { CodexAccount } from '../types/codex';
import {
  getRecommendedAntigravityAccount,
  getRecommendedCodexAccount,
} from './floatingCardSelectors';

const NOW = 1_800_000_000;
const isoAt = (ts: number) => new Date(ts * 1000).toISOString();

function agAccount(
  id: string,
  models: Array<{ name: string; percentage: number; reset_time: string }>,
): Account {
  return {
    id,
    email: `${id}@example.com`,
    token: {
      access_token: 'test',
      refresh_token: 'test',
      expires_in: 3600,
      expiry_timestamp: NOW + 3600,
      token_type: 'Bearer',
    },
    quota: {
      models,
      last_updated: NOW,
      is_forbidden: false,
    },
    disabled: false,
    created_at: NOW,
    last_used: NOW,
  };
}

function codexAccount(
  id: string,
  hourly: number,
  weekly: number,
  weeklyResetTime: number | null,
): CodexAccount {
  return {
    id,
    email: `${id}@example.com`,
    tokens: {
      id_token: 'test',
      access_token: 'test',
    },
    quota: {
      hourly_percentage: hourly,
      weekly_percentage: weekly,
      weekly_reset_time: weeklyResetTime ?? undefined,
    },
    created_at: NOW,
    last_used: NOW,
  };
}

test('getRecommendedAntigravityAccount prefers soonest renewing ample account', () => {
  const later = isoAt(NOW + 7200);
  const earlier = isoAt(NOW + 3600);
  const soonest = isoAt(NOW + 60);

  const recommended = getRecommendedAntigravityAccount(
    [
      agAccount('current', [{ name: 'gemini-5h', percentage: 0, reset_time: later }]),
      agAccount('more_quota', [
        { name: 'gemini-5h', percentage: 100, reset_time: later },
        { name: 'gemini-weekly', percentage: 100, reset_time: later },
        { name: '3p-5h', percentage: 100, reset_time: later },
        { name: '3p-weekly', percentage: 100, reset_time: later },
      ]),
      agAccount('earlier', [
        { name: 'gemini:5h', percentage: 50, reset_time: earlier },
        { name: 'gemini:weekly', percentage: 60, reset_time: earlier },
        { name: 'claude:5h', percentage: 50, reset_time: later },
        { name: 'claude:weekly', percentage: 60, reset_time: later },
      ]),
      agAccount('low_short', [
        { name: 'gemini-5h', percentage: 49, reset_time: soonest },
        { name: 'gemini-weekly', percentage: 90, reset_time: soonest },
      ]),
    ],
    'current',
    NOW,
  );

  assert.equal(recommended?.id, 'earlier');
});

test('getRecommendedAntigravityAccount ignores elapsed/unknown resets and falls back to quota', () => {
  const elapsed = isoAt(NOW - 10);
  const upcoming = isoAt(NOW + 3600);

  const withUpcoming = getRecommendedAntigravityAccount(
    [
      agAccount('elapsed', [
        { name: 'gemini-5h', percentage: 100, reset_time: elapsed },
        { name: 'gemini-weekly', percentage: 100, reset_time: elapsed },
      ]),
      agAccount('unknown', [
        { name: 'gemini-5h', percentage: 100, reset_time: '' },
        { name: 'gemini-weekly', percentage: 100, reset_time: '' },
      ]),
      agAccount('upcoming', [
        { name: 'gemini-5h', percentage: 60, reset_time: upcoming },
        { name: 'gemini-weekly', percentage: 60, reset_time: upcoming },
        { name: '3p-5h', percentage: 100, reset_time: '' },
        { name: '3p-weekly', percentage: 100, reset_time: '' },
      ]),
    ],
    'other',
    NOW,
  );
  assert.equal(withUpcoming?.id, 'upcoming');

  const fallback = getRecommendedAntigravityAccount(
    [
      agAccount('low_soon', [
        { name: 'gemini-5h', percentage: 20, reset_time: upcoming },
        { name: 'gemini-weekly', percentage: 50, reset_time: upcoming },
      ]),
      agAccount('higher_later', [
        { name: 'gemini-5h', percentage: 40, reset_time: isoAt(NOW + 7200) },
        { name: 'gemini-weekly', percentage: 80, reset_time: isoAt(NOW + 7200) },
      ]),
    ],
    'other',
    NOW,
  );
  assert.equal(fallback?.id, 'higher_later');
});

test('getRecommendedCodexAccount prefers soonest renewing ample account', () => {
  const recommended = getRecommendedCodexAccount(
    [
      codexAccount('current', 0, 10, NOW + 3600),
      codexAccount('more_quota', 100, 100, NOW + 7200),
      codexAccount('earlier', 50, 80, NOW + 3600),
      codexAccount('low_hourly', 49, 90, NOW + 60),
      codexAccount('exhausted_weekly', 100, 0, NOW + 30),
    ],
    'current',
    NOW,
  );
  assert.equal(recommended?.id, 'earlier');

  const fallback = getRecommendedCodexAccount(
    [
      codexAccount('elapsed', 100, 100, NOW - 1),
      codexAccount('unknown', 100, 100, null),
      codexAccount('upcoming', 60, 80, NOW + 3600),
    ],
    'other',
    NOW,
  );
  assert.equal(fallback?.id, 'upcoming');
});
