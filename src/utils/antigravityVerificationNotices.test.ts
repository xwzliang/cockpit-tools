import assert from 'node:assert/strict';
import test from 'node:test';
import type { Account } from '../types/account';
import { verificationNoticeKey, verificationNotices } from './antigravityVerificationNotices';

const account = {
  id: 'account-a', name: 'Alice', email: 'alice@example.test',
  disabled: true, disabled_reason: 'verification_required', disabled_at: 100,
} as Account;

test('verification notices identify affected accounts, independent of quota', () => {
  assert.deepEqual(verificationNotices([account], []), [account]);
  assert.deepEqual(verificationNotices([
    { ...account, disabled: false },
    { ...account, disabled_reason: 'invalid_grant' },
  ], []), []);
});
test('dismissal hides the same incident across refreshes without clearing verification', () => {
  const dismissed = [verificationNoticeKey(account)];
  assert.deepEqual(verificationNotices([{ ...account }], dismissed), []);
  assert.equal(account.disabled_reason, 'verification_required');
  assert.equal(verificationNotices([{ ...account, disabled_at: 200 }], dismissed).length, 1);
});
test('dismissal is per account', () => {
  const second = { ...account, id: 'account-b' };
  assert.deepEqual(verificationNotices([account, second], [verificationNoticeKey(account)]), [second]);
});
