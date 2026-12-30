import { invoke } from '@tauri-apps/api/core';
import i18n from '../i18n';
import type { WorkbuddyAccount } from '../types/workbuddy';
import type { CheckinResponse, CheckinStatusResponse } from '../types/codebuddy';
import type { WorkbuddyOAuthLoginStartResponse } from './workbuddyService';

export const listWorkbuddyAiAccounts = () =>
  invoke<WorkbuddyAccount[]>('list_workbuddy_ai_accounts');
export const deleteWorkbuddyAiAccounts = (accountIds: string[]) =>
  invoke<void>('delete_workbuddy_ai_accounts', { accountIds });
export const deleteWorkbuddyAiAccount = (accountId: string) =>
  deleteWorkbuddyAiAccounts([accountId]);
export const importWorkbuddyAiFromJson = (jsonContent: string) =>
  invoke<WorkbuddyAccount[]>('import_workbuddy_ai_from_json', { jsonContent });
export const importWorkbuddyAiFromLocal = () =>
  invoke<WorkbuddyAccount[]>('import_workbuddy_ai_from_local');
export const exportWorkbuddyAiAccounts = (accountIds: string[]) =>
  invoke<string>('export_workbuddy_ai_accounts', { accountIds });

function oauthError(error: unknown): never {
  const code = String(error);
  if (code === 'WORKBUDDY_AI_NETWORK_TIMEOUT' || code === 'WORKBUDDY_AI_LOGIN_TIMEOUT') {
    throw new Error(
      i18n.t('common.networkErrors.directTimeout', {
        target: 'WorkBuddy AI',
        defaultValue: 'Connection to WorkBuddy AI timed out',
      }),
    );
  }
  if (code === 'WORKBUDDY_AI_NETWORK_CONNECTION') {
    throw new Error(
      i18n.t('common.networkErrors.directConnection', {
        target: 'WorkBuddy AI',
        defaultValue: 'Failed to connect to WorkBuddy AI',
      }),
    );
  }
  throw error;
}

export const startWorkbuddyAiOAuthLogin = () =>
  invoke<WorkbuddyOAuthLoginStartResponse>('workbuddy_ai_oauth_login_start').catch(oauthError);
export const completeWorkbuddyAiOAuthLogin = (loginId: string) =>
  invoke<WorkbuddyAccount>('workbuddy_ai_oauth_login_complete', { loginId }).catch(oauthError);
export const cancelWorkbuddyAiOAuthLogin = (loginId?: string) =>
  invoke<void>('workbuddy_ai_oauth_login_cancel', { loginId: loginId ?? null });
export const addWorkbuddyAiAccountWithToken = (accessToken: string) =>
  invoke<WorkbuddyAccount>('add_workbuddy_ai_account_with_token', { accessToken });
export const refreshWorkbuddyAiToken = (accountId: string) =>
  invoke<WorkbuddyAccount>('refresh_workbuddy_ai_token', { accountId });
export const refreshAllWorkbuddyAiTokens = () =>
  invoke<number>('refresh_all_workbuddy_ai_tokens');
export const updateWorkbuddyAiAccountTags = (accountId: string, tags: string[]) =>
  invoke<WorkbuddyAccount>('update_workbuddy_ai_account_tags', { accountId, tags });
export const switchWorkbuddyAiAccount = (accountId: string) =>
  invoke<void>('switch_workbuddy_ai_account', { accountId });
export const getCheckinStatusWorkbuddyAi = (accountId: string) =>
  invoke<CheckinStatusResponse>('get_checkin_status_workbuddy_ai', { accountId });
export const checkinWorkbuddyAi = (accountId: string) =>
  invoke<CheckinResponse>('checkin_workbuddy_ai', { accountId });
