import type { Account } from '../types/account';

export function verificationNoticeKey(account: Pick<Account, 'id' | 'disabled_at'>): string {
  return JSON.stringify([account.id, account.disabled_at ?? 0]);
}

export function verificationNotices(accounts: Account[], dismissed: string[]): Account[] {
  const hidden = new Set(dismissed);
  return accounts.filter(account => account.disabled
    && account.disabled_reason === 'verification_required'
    && !hidden.has(verificationNoticeKey(account)));
}
