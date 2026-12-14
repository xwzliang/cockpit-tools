import assert from 'node:assert/strict';
import { beforeEach, describe, it } from 'node:test';
import {
  armCodexAutoReset,
  CODEX_AUTO_RESET_STORAGE_KEY,
  disarmCodexAutoReset,
  getCodexAutoResetThreshold,
  getCodexAvailableResetCreditsCount,
  getCodexEarliestResetCreditExpiresAt,
  getCodexWeeklyQuotaPercentage,
  isCodexAutoResetArmed,
  readArmedAccountIds,
  shouldTriggerCodexAutoReset,
  shouldTriggerCodexExpiringAutoReset,
  executeCodexAutoResetIfEligible,
} from '../src/utils/codexAutoReset.ts';
import type { CodexAccount, CodexQuota } from '../src/types/codex.ts';

// Mock localStorage for test environment
class MockLocalStorage {
  private store = new Map<string, string>();
  getItem(key: string): string | null {
    return this.store.get(key) ?? null;
  }
  setItem(key: string, value: string): void {
    this.store.set(key, value);
  }
  removeItem(key: string): void {
    this.store.delete(key);
  }
  clear(): void {
    this.store.clear();
  }
}

function accountWithQuota(quota: Partial<CodexQuota>): CodexAccount {
  return {
    id: 'account',
    auth_mode: 'oauth',
    quota: {
      hourly_percentage: 25,
      hourly_window_present: true,
      hourly_window_minutes: 300,
      weekly_percentage: 0,
      weekly_window_present: true,
      weekly_window_minutes: 10_080,
      reset_credits_available: 1,
      ...quota,
    },
  } as CodexAccount;
}

describe('codexAutoReset helpers', () => {
  beforeEach(() => {
    const mockStorage = new MockLocalStorage();
    (globalThis as unknown as { localStorage: MockLocalStorage }).localStorage = mockStorage;
    mockStorage.clear();
  });

  it('arms and disarms account IDs in localStorage', () => {
    assert.equal(isCodexAutoResetArmed('acc-1'), false);
    armCodexAutoReset('acc-1');
    assert.equal(isCodexAutoResetArmed('acc-1'), true);

    const armed = readArmedAccountIds();
    assert.equal(armed.has('acc-1'), true);
    assert.equal(armed.size, 1);

    armCodexAutoReset('acc-2');
    assert.equal(isCodexAutoResetArmed('acc-2'), true);
    assert.equal(readArmedAccountIds().size, 2);

    disarmCodexAutoReset('acc-1');
    assert.equal(isCodexAutoResetArmed('acc-1'), false);
    assert.equal(isCodexAutoResetArmed('acc-2'), true);
    assert.equal(readArmedAccountIds().size, 1);

    disarmCodexAutoReset('acc-2');
    assert.equal(isCodexAutoResetArmed('acc-2'), false);
    assert.equal(readArmedAccountIds().size, 0);
  });

  it('calculates available reset credits count', () => {
    const nowSec = Math.floor(Date.now() / 1000);
    const accountWithDirect = {
      id: 'acc-1',
      quota: {
        reset_credits_available: 3,
        reset_credits: [],
      },
    } as unknown as CodexAccount;
    assert.equal(getCodexAvailableResetCreditsCount(accountWithDirect), 3);

    const accountWithCredits = {
      id: 'acc-2',
      quota: {
        reset_credits: [
          { id: '1', status: 'available', expires_at: nowSec + 3600 },
          { id: '2', status: 'redeemed', expires_at: nowSec + 3600 },
          { id: '3', status: 'available', expires_at: nowSec - 100 }, // expired
          { id: '4', status: 'available', expires_at: nowSec + 7200 },
        ],
      },
    } as unknown as CodexAccount;
    assert.equal(getCodexAvailableResetCreditsCount(accountWithCredits), 2);
  });

  it('finds earliest reset credit expiration time', () => {
    const nowSec = Math.floor(Date.now() / 1000);
    const accountExplicit = {
      id: 'acc-1',
      quota: {
        reset_credits_next_expires_at: nowSec + 500,
        reset_credits: [],
      },
    } as unknown as CodexAccount;
    assert.equal(getCodexEarliestResetCreditExpiresAt(accountExplicit), nowSec + 500);

    const accountFromList = {
      id: 'acc-2',
      quota: {
        reset_credits: [
          { id: '1', status: 'available', expires_at: nowSec + 9000 },
          { id: '2', status: 'available', expires_at: nowSec + 1000 },
          { id: '3', status: 'redeemed', expires_at: nowSec + 200 }, // redeemed, ignored
          { id: '4', status: 'available', expires_at: nowSec + 5000 },
        ],
      },
    } as unknown as CodexAccount;
    assert.equal(getCodexEarliestResetCreditExpiresAt(accountFromList), nowSec + 1000);
  });

  it('triggers auto-reset when condition (weekly_percentage <= 1) is met and account is armed', () => {
    armCodexAutoReset('acc-target');

    const baseAccount: CodexAccount = {
      id: 'acc-target',
      email: 'test@example.com',
      tokens: { access_token: 'tok' },
      created_at: Date.now(),
      last_used: Date.now(),
      quota: {
        hourly_percentage: 50,
        weekly_percentage: 1, // 1% remaining -> should trigger
        reset_credits_available: 2,
      },
    };

    assert.equal(shouldTriggerCodexAutoReset(baseAccount), true);

    // 0% remaining -> should trigger
    const zeroRemaining = {
      ...baseAccount,
      quota: { ...baseAccount.quota!, weekly_percentage: 0 },
    };
    assert.equal(shouldTriggerCodexAutoReset(zeroRemaining), true);

    // 0.5% remaining -> should trigger
    const pointFiveRemaining = {
      ...baseAccount,
      quota: { ...baseAccount.quota!, weekly_percentage: 0.5 },
    };
    assert.equal(shouldTriggerCodexAutoReset(pointFiveRemaining), true);

    // 1.01% or 2% remaining -> should NOT trigger
    const twoRemaining = {
      ...baseAccount,
      quota: { ...baseAccount.quota!, weekly_percentage: 2 },
    };
    assert.equal(shouldTriggerCodexAutoReset(twoRemaining), false);

    // 0 reset credits -> should NOT trigger
    const noCredits = {
      ...baseAccount,
      quota: { ...baseAccount.quota!, reset_credits_available: 0 },
    };
    assert.equal(shouldTriggerCodexAutoReset(noCredits), false);

    // Unarmed account -> should NOT trigger
    disarmCodexAutoReset('acc-target');
    assert.equal(shouldTriggerCodexAutoReset(baseAccount), false);

    // API Key account -> should NOT trigger
    armCodexAutoReset('acc-apikey');
    const apiKeyAccount = {
      ...baseAccount,
      id: 'acc-apikey',
      auth_mode: 'apikey',
      openai_api_key: 'sk-1234',
    };
    assert.equal(shouldTriggerCodexAutoReset(apiKeyAccount), false);

    // Pro account with single weekly window (e.g. Pro 5X in user scenario)
    armCodexAutoReset('acc-pro-single-window');
    const proSingleWindowAccount: CodexAccount = {
      id: 'acc-pro-single-window',
      email: 'pro@example.com',
      tokens: { access_token: 'tok' },
      plan_type: 'pro',
      created_at: Date.now(),
      last_used: Date.now(),
      quota: {
        hourly_percentage: 1, // 1% weekly in primary window
        hourly_window_minutes: 10080, // 7 days = 10080 mins
        hourly_window_present: true,
        weekly_percentage: 0,
        weekly_window_present: false, // marked false because backend placed weekly in primary
        reset_credits_available: 2,
      },
    };
    assert.equal(getCodexWeeklyQuotaPercentage(proSingleWindowAccount), 1);
    assert.equal(shouldTriggerCodexAutoReset(proSingleWindowAccount), true);

    // Floating percentage that renders as 1% on UI (e.g. 1.2%)
    armCodexAutoReset('acc-floating');
    const floatingOnePointTwo = {
      ...baseAccount,
      id: 'acc-floating',
      quota: { ...baseAccount.quota!, weekly_percentage: 1.2 },
    };
    assert.equal(getCodexWeeklyQuotaPercentage(floatingOnePointTwo), 1);
    assert.equal(shouldTriggerCodexAutoReset(floatingOnePointTwo), true);

    // 5h-only account with 1% remaining -> should NOT trigger because 5h is NOT weekly
    armCodexAutoReset('acc-five-hour-only');
    const fiveHourOnlyAccount: CodexAccount = {
      id: 'acc-five-hour-only',
      email: 'fivehour@example.com',
      tokens: { access_token: 'tok' },
      created_at: Date.now(),
      last_used: Date.now(),
      quota: {
        hourly_percentage: 1,
        hourly_window_minutes: 300, // 5 hours
        hourly_window_present: true,
        weekly_percentage: 0,
        weekly_window_present: false,
        reset_credits_available: 2,
      },
    };
    assert.equal(getCodexWeeklyQuotaPercentage(fiveHourOnlyAccount), null);
    assert.equal(shouldTriggerCodexAutoReset(fiveHourOnlyAccount), false);

    // Pending OAuth account -> should NOT trigger
    armCodexAutoReset('acc-pending');
    const pendingAccount = {
      ...baseAccount,
      id: 'acc-pending',
      authorization_status: 'pending',
    };
    assert.equal(shouldTriggerCodexAutoReset(pendingAccount), false);
  });

  it('triggers expiring auto-reset when credit is expiring in <= 10 minutes', () => {
    const nowSec = 1700000000;
    const baseAccount = {
      id: 'acc-expiring',
      email: 'test-expiring@example.com',
      tokens: { access_token: 'tok' },
      created_at: Date.now(),
      last_used: Date.now(),
      quota: {
        reset_credits_available: 1,
        reset_credits_next_expires_at: nowSec + 300, // 5 mins left -> <= 10m -> trigger
      },
    } as unknown as CodexAccount;

    // 5 minutes remaining -> triggers
    assert.equal(shouldTriggerCodexExpiringAutoReset(baseAccount, nowSec), true);

    // Exactly 10 minutes (600s) remaining -> triggers
    const tenMinAccount = {
      ...baseAccount,
      quota: {
        reset_credits_available: 1,
        reset_credits_next_expires_at: nowSec + 600,
      },
    } as unknown as CodexAccount;
    assert.equal(shouldTriggerCodexExpiringAutoReset(tenMinAccount, nowSec), true);

    // 15 minutes remaining -> does NOT trigger
    const fifteenMinAccount = {
      ...baseAccount,
      quota: {
        reset_credits_available: 1,
        reset_credits_next_expires_at: nowSec + 900,
      },
    } as unknown as CodexAccount;
    assert.equal(shouldTriggerCodexExpiringAutoReset(fifteenMinAccount, nowSec), false);

    // Already expired -> does NOT trigger
    const expiredAccount = {
      ...baseAccount,
      quota: {
        reset_credits_available: 1,
        reset_credits_next_expires_at: nowSec - 10,
      },
    } as unknown as CodexAccount;
    assert.equal(shouldTriggerCodexExpiringAutoReset(expiredAccount, nowSec), false);
  });

  it('executes auto-reset in a single-shot manner and immediately unchecks/disarms', async () => {
    armCodexAutoReset('acc-exec');
    assert.equal(isCodexAutoResetArmed('acc-exec'), true);

    const eligibleAccount: CodexAccount = {
      id: 'acc-exec',
      email: 'user@example.com',
      tokens: { access_token: 'tok' },
      created_at: Date.now(),
      last_used: Date.now(),
      quota: {
        hourly_percentage: 10,
        weekly_percentage: 1, // <= 1%
        reset_credits_available: 2,
      },
    };

    let consumeCalls = 0;
    let refreshCalls = 0;
    const executed = await executeCodexAutoResetIfEligible([eligibleAccount], {
      consumeCredit: async (id) => {
        consumeCalls += 1;
        assert.equal(id, 'acc-exec');
      },
      refreshQuota: async (id) => {
        refreshCalls += 1;
        assert.equal(id, 'acc-exec');
      },
    });

    assert.deepEqual(executed, ['acc-exec']);
    assert.equal(consumeCalls, 1);
    assert.equal(refreshCalls, 1);

    // CRITICAL: Account must now be disarmed / unchecked!
    assert.equal(isCodexAutoResetArmed('acc-exec'), false);

    // Calling it again must NOT execute (single-shot guarantee)
    const secondPass = await executeCodexAutoResetIfEligible([eligibleAccount], {
      consumeCredit: async () => {
        consumeCalls += 1;
      },
    });
    assert.deepEqual(secondPass, []);
    assert.equal(consumeCalls, 1);
  });

  it('keeps legacy ≤1% settings and replaces the selected threshold per account', async () => {
    globalThis.localStorage.setItem(CODEX_AUTO_RESET_STORAGE_KEY, JSON.stringify(['legacy', 'account']));
    const account = accountWithQuota({ weekly_percentage: 1 });
    const consumeCredit = async () => {};
    const refreshQuota = async () => {};

    assert.equal(getCodexAutoResetThreshold('account'), 1);
    armCodexAutoReset('account', 0);
    assert.equal(getCodexAutoResetThreshold('account'), 0);
    assert.equal(getCodexAutoResetThreshold('legacy'), 1);
    assert.deepEqual(await executeCodexAutoResetIfEligible([account], { consumeCredit, refreshQuota }), []);

    armCodexAutoReset('account', 1);
    assert.deepEqual(await executeCodexAutoResetIfEligible([account], { consumeCredit, refreshQuota }), ['account']);
  });

  it('waits for an actual 0% weekly window and spends only one credit even with overlapping checks', async () => {
    armCodexAutoReset('account', 0);
    const calls: string[] = [];
    const options = {
      consumeCredit: async () => { calls.push('consume'); },
      refreshQuota: async () => { calls.push('refresh'); },
    };

    for (const quota of [
      { weekly_percentage: 0.4 },
      { weekly_percentage: undefined },
      { weekly_window_present: false, hourly_percentage: 0 },
      { weekly_reset_time: 1 },
      { reset_credits_available: 0 },
    ]) {
      assert.deepEqual(await executeCodexAutoResetIfEligible([accountWithQuota(quota)], options), []);
      assert.equal(getCodexAutoResetThreshold('account'), 0);
    }
    assert.deepEqual(calls, []);

    const exhausted = accountWithQuota({});
    assert.deepEqual(await Promise.all([
      executeCodexAutoResetIfEligible([exhausted], options),
      executeCodexAutoResetIfEligible([exhausted], options),
    ]), [['account'], []]);
    assert.deepEqual(calls, ['consume', 'refresh']);
    assert.equal(getCodexAutoResetThreshold('account'), undefined);
  });

  it('recognizes a weekly quota reported as the only window', async () => {
    armCodexAutoReset('account', 0);
    const account = accountWithQuota({
      hourly_percentage: 0,
      hourly_window_minutes: 10_080,
      weekly_percentage: 100,
      weekly_window_present: false,
    });
    const executed = await executeCodexAutoResetIfEligible([account], {
      consumeCredit: async () => {},
      refreshQuota: async () => {},
    });
    assert.deepEqual(executed, ['account']);
  });
});
