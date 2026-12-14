import {
  CodexAccount,
  CodexResetCredit,
  getCodexQuotaWindows,
  type CodexQuotaWindow,
  isCodexAgentIdentityAccount,
  isCodexApiKeyAccount,
  isCodexPendingOAuthAccount,
} from '../types/codex';

const APP_PROFILE = (
  typeof import.meta !== 'undefined' && import.meta.env?.VITE_COCKPIT_TOOLS_PROFILE
    ? String(import.meta.env.VITE_COCKPIT_TOOLS_PROFILE)
    : ''
).trim();

const STORAGE_PROFILE_SUFFIX =
  APP_PROFILE && APP_PROFILE !== 'prod' ? `.${APP_PROFILE}` : '';

export const CODEX_AUTO_RESET_STORAGE_KEY = `agtools.codex.auto_reset_armed_accounts${STORAGE_PROFILE_SUFFIX}`;
export const CODEX_AUTO_RESET_EVENT_NAME = 'codex:auto-reset-armed-changed';

export type CodexAutoResetThreshold = 0 | 1;

type ArmedAccounts = Map<string, CodexAutoResetThreshold>;
let inMemoryArmedAccounts: ArmedAccounts = new Map();

function getLocalStorage(): Storage | null {
  if (typeof window !== 'undefined' && window.localStorage) {
    return window.localStorage;
  }
  if (typeof globalThis !== 'undefined' && (globalThis as unknown as { localStorage?: Storage }).localStorage) {
    return (globalThis as unknown as { localStorage?: Storage }).localStorage ?? null;
  }
  return null;
}

function readArmedAccounts(): ArmedAccounts {
  const storage = getLocalStorage();
  if (!storage) return new Map(inMemoryArmedAccounts);

  const accounts: ArmedAccounts = new Map();
  try {
    const raw = storage.getItem(CODEX_AUTO_RESET_STORAGE_KEY);
    if (!raw) return accounts;
    const parsed: unknown = JSON.parse(raw);
    if (Array.isArray(parsed)) {
      // The original format stored account IDs armed at ≤ 1%.
      for (const id of parsed) {
        if (typeof id === 'string' && id.length > 0) accounts.set(id, 1);
      }
    } else if (parsed && typeof parsed === 'object') {
      for (const [id, threshold] of Object.entries(parsed)) {
        if (id && (threshold === 0 || threshold === 1)) accounts.set(id, threshold);
      }
    }
  } catch (error) {
    console.warn('[codexAutoReset] Failed to parse armed accounts from localStorage:', error);
  }
  return accounts;
}

function persistArmedAccounts(accounts: ArmedAccounts): void {
  inMemoryArmedAccounts = new Map(accounts);
  const storage = getLocalStorage();
  if (!storage) return;

  try {
    storage.setItem(CODEX_AUTO_RESET_STORAGE_KEY, JSON.stringify(Object.fromEntries(accounts)));
  } catch (error) {
    console.warn('[codexAutoReset] Failed to persist armed accounts to localStorage:', error);
  }
}

function notifyArmedStateChanged(accountId: string, armed: boolean): void {
  if (typeof window !== 'undefined' && typeof window.dispatchEvent === 'function') {
    try {
      window.dispatchEvent(
        new CustomEvent(CODEX_AUTO_RESET_EVENT_NAME, {
          detail: { accountId, armed },
        }),
      );
    } catch {
      // Ignore if event dispatching is not supported
    }
  }
}

export function getCodexAutoResetThreshold(accountId: string): CodexAutoResetThreshold | undefined {
  return readArmedAccounts().get(accountId);
}

export function readArmedAccountIds(): Set<string> {
  return new Set(readArmedAccounts().keys());
}

export function isCodexAutoResetArmed(accountId: string): boolean {
  return getCodexAutoResetThreshold(accountId) !== undefined;
}

export function armCodexAutoReset(accountId: string, threshold: CodexAutoResetThreshold = 1): void {
  if (!accountId) return;
  const accounts = readArmedAccounts();
  if (accounts.get(accountId) === threshold) return;
  accounts.set(accountId, threshold);
  persistArmedAccounts(accounts);
  notifyArmedStateChanged(accountId, true);
}

export function disarmCodexAutoReset(accountId: string): void {
  const accounts = readArmedAccounts();
  if (!accounts.delete(accountId)) return;
  persistArmedAccounts(accounts);
  notifyArmedStateChanged(accountId, false);
}

export function isAvailableResetCredit(credit: CodexResetCredit): boolean {
  const normalizedStatus = (credit.status || credit.raw_status || 'available')
    .trim()
    .toLowerCase();
  if (
    normalizedStatus === 'redeemed' ||
    normalizedStatus === 'used' ||
    normalizedStatus === 'consumed' ||
    normalizedStatus === 'expired'
  ) {
    return false;
  }
  return !(
    typeof credit.expires_at === 'number' &&
    Number.isFinite(credit.expires_at) &&
    credit.expires_at <= Math.floor(Date.now() / 1000)
  );
}

export function getCodexEarliestResetCreditExpiresAt(
  account: CodexAccount,
): number | null {
  const explicit = account.quota?.reset_credits_next_expires_at;
  if (typeof explicit === 'number' && Number.isFinite(explicit)) {
    return explicit;
  }

  const credits = Array.isArray(account.quota?.reset_credits)
    ? account.quota.reset_credits
    : [];

  const availableExpires = credits
    .filter(isAvailableResetCredit)
    .map((c) => c.expires_at)
    .filter(
      (v): v is number => typeof v === 'number' && Number.isFinite(v),
    )
    .sort((a, b) => a - b);

  return availableExpires[0] ?? null;
}

export function getCodexAvailableResetCreditsCount(
  account: CodexAccount,
): number {
  const direct = account.quota?.reset_credits_available;
  if (typeof direct === 'number' && Number.isFinite(direct)) {
    return direct;
  }
  const credits = Array.isArray(account.quota?.reset_credits)
    ? account.quota.reset_credits
    : [];
  return credits.filter(isAvailableResetCredit).length;
}

function getCodexWeeklyQuotaWindow(account: CodexAccount): CodexQuotaWindow | undefined {
  const windows = getCodexQuotaWindows(account.quota);
  // A single weekly window can be reported as primary.
  return windows.find((window) => window.id === 'secondary') ??
    windows.find((window) =>
      window.label === 'Weekly' ||
      window.label.endsWith('Week') ||
      (window.windowMinutes ?? 0) >= 6 * 24 * 60,
    );
}

export function getCodexWeeklyQuotaPercentage(account: CodexAccount): number | null {
  return getCodexWeeklyQuotaWindow(account)?.percentage ?? null;
}

export function shouldTriggerCodexAutoReset(
  account: CodexAccount,
  threshold = getCodexAutoResetThreshold(account.id),
): boolean {
  if (
    threshold === undefined ||
    isCodexApiKeyAccount(account) ||
    isCodexAgentIdentityAccount(account) ||
    isCodexPendingOAuthAccount(account) ||
    getCodexAvailableResetCreditsCount(account) <= 0
  ) {
    return false;
  }

  if (threshold === 1) {
    const percentage = getCodexWeeklyQuotaPercentage(account);
    return percentage != null && percentage <= threshold;
  }

  const quota = account.quota;
  const weeklyWindow = getCodexWeeklyQuotaWindow(account);
  if (!quota || !weeklyWindow || account.quota_error) return false;
  // Refresh must observe the new window once the reported reset time passes.
  if (weeklyWindow.resetTime != null && weeklyWindow.resetTime <= Date.now() / 1000) {
    return false;
  }
  // Display percentages are rounded and use 0 for missing values.
  return weeklyWindow.id === 'secondary'
    ? quota.weekly_percentage === 0
    : quota.hourly_window_present !== false && quota.hourly_percentage === 0;
}

/**
 * Checks whether an account has an available reset credit expiring within 10 minutes (600s).
 */
export function shouldTriggerCodexExpiringAutoReset(
  account: CodexAccount,
  nowSec = Math.floor(Date.now() / 1000),
): boolean {
  if (!account?.id) return false;
  if (
    isCodexApiKeyAccount(account) ||
    isCodexAgentIdentityAccount(account) ||
    isCodexPendingOAuthAccount(account)
  ) {
    return false;
  }

  const availableCount = getCodexAvailableResetCreditsCount(account);
  if (availableCount <= 0) {
    return false;
  }

  const earliestExpiresAt = getCodexEarliestResetCreditExpiresAt(account);
  if (earliestExpiresAt == null) {
    return false;
  }

  // 10 minutes before expiration: expires_at - 600 <= now < expires_at
  return nowSec >= earliestExpiresAt - 600 && nowSec < earliestExpiresAt;
}

export const CODEX_AUTO_RESET_EXECUTED_EVENT_NAME = 'codex:auto-reset-executed';

export function subscribeCodexAutoReset(listener: () => void): () => void {
  if (typeof window === 'undefined' || typeof window.addEventListener !== 'function') {
    return () => {};
  }
  const handler = () => listener();
  window.addEventListener(CODEX_AUTO_RESET_EVENT_NAME, handler);
  window.addEventListener('storage', handler);
  return () => {
    window.removeEventListener(CODEX_AUTO_RESET_EVENT_NAME, handler);
    window.removeEventListener('storage', handler);
  };
}

interface CodexAutoResetExecutedDetail {
  accountId: string;
  accountName: string;
  threshold: CodexAutoResetThreshold;
  success: boolean;
  error?: string;
}

export function subscribeCodexAutoResetExecuted(
  listener: (detail: CodexAutoResetExecutedDetail) => void,
): () => void {
  if (typeof window === 'undefined' || typeof window.addEventListener !== 'function') {
    return () => {};
  }
  const handler = (event: Event) => {
    const customEvent = event as CustomEvent<CodexAutoResetExecutedDetail>;
    if (customEvent.detail) {
      listener(customEvent.detail);
    }
  };
  window.addEventListener(CODEX_AUTO_RESET_EXECUTED_EVENT_NAME, handler);
  return () => {
    window.removeEventListener(CODEX_AUTO_RESET_EXECUTED_EVENT_NAME, handler);
  };
}

export interface CodexAutoResetExecutionOptions {
  consumeCredit?: (accountId: string) => Promise<void>;
  refreshQuota?: (accountId: string) => Promise<unknown>;
  onExecuted?: (account: CodexAccount) => void;
  onError?: (account: CodexAccount, error: unknown) => void;
}

const activeAutoResetInFlight = new Set<string>();

export async function executeCodexAutoResetIfEligible(
  accounts: CodexAccount[],
  options: CodexAutoResetExecutionOptions = {},
): Promise<string[]> {
  const armedAccounts = readArmedAccounts();
  if (armedAccounts.size === 0) return [];

  const executedIds: string[] = [];
  for (const account of accounts) {
    const threshold = armedAccounts.get(account.id);
    if (
      threshold === undefined ||
      activeAutoResetInFlight.has(account.id) ||
      getCodexAutoResetThreshold(account.id) !== threshold ||
      !shouldTriggerCodexAutoReset(account, threshold)
    ) {
      continue;
    }
    activeAutoResetInFlight.add(account.id);
    // Crucial: immediately disarm before API call to ensure single-shot
    disarmCodexAutoReset(account.id);

    const accountName = account.email || account.id;

    try {
      if (options.consumeCredit) {
        await options.consumeCredit(account.id);
      } else {
        const { consumeCodexResetCredit } = await import('../services/codexService');
        await consumeCodexResetCredit(account.id);
      }

      executedIds.push(account.id);
      options.onExecuted?.(account);

      if (typeof window !== 'undefined' && typeof window.dispatchEvent === 'function') {
        window.dispatchEvent(
          new CustomEvent(CODEX_AUTO_RESET_EXECUTED_EVENT_NAME, {
            detail: {
              accountId: account.id,
              accountName,
              threshold,
              success: true,
            },
          }),
        );
      }

      try {
        if (options.refreshQuota) {
          await options.refreshQuota(account.id);
        } else {
          const { refreshCodexQuota } = await import('../services/codexService');
          await refreshCodexQuota(account.id);
        }
      } catch (refreshErr) {
        console.warn('[codexAutoReset] Quota refresh after auto-reset failed:', refreshErr);
      }
    } catch (error) {
      console.error('[codexAutoReset] Failed to consume auto-reset credit for', account.id, error);
      const errorMessage = String(error).replace(/^Error:\s*/, '');
      options.onError?.(account, error);

      if (typeof window !== 'undefined' && typeof window.dispatchEvent === 'function') {
        window.dispatchEvent(
          new CustomEvent(CODEX_AUTO_RESET_EXECUTED_EVENT_NAME, {
            detail: {
              accountId: account.id,
              accountName,
              threshold,
              success: false,
              error: errorMessage,
            },
          }),
        );
      }
    } finally {
      activeAutoResetInFlight.delete(account.id);
    }
  }

  return executedIds;
}
