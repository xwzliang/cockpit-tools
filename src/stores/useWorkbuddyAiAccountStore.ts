import * as service from '../services/workbuddyAiService';
import { getProviderCurrentAccountId } from '../services/providerCurrentAccountService';
import {
  type WorkbuddyAccount,
  getWorkbuddyAccountDisplayEmail,
  getWorkbuddyPlanBadge,
  getWorkbuddyUsage,
} from '../types/workbuddy';
import { createProviderAccountStore } from './createProviderAccountStore';

export const useWorkbuddyAiAccountStore = createProviderAccountStore<WorkbuddyAccount>(
  'agtools.workbuddy_ai.accounts.cache',
  {
    listAccounts: service.listWorkbuddyAiAccounts,
    deleteAccount: service.deleteWorkbuddyAiAccount,
    deleteAccounts: service.deleteWorkbuddyAiAccounts,
    injectAccount: service.switchWorkbuddyAiAccount,
    refreshToken: service.refreshWorkbuddyAiToken,
    refreshAllTokens: service.refreshAllWorkbuddyAiTokens,
    importFromJson: service.importWorkbuddyAiFromJson,
    exportAccounts: service.exportWorkbuddyAiAccounts,
    updateAccountTags: service.updateWorkbuddyAiAccountTags,
  },
  {
    getDisplayEmail: getWorkbuddyAccountDisplayEmail,
    getPlanBadge: getWorkbuddyPlanBadge,
    getUsage: getWorkbuddyUsage,
  },
  {
    platformId: 'workbuddy_ai',
    acceptEmptyCurrentAccountId: true,
    currentAccountIdKey: 'agtools.workbuddy_ai.current_account_id',
    resolveCurrentAccountId: () => getProviderCurrentAccountId('workbuddy_ai'),
  },
);
