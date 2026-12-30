import { PlatformOverviewTabsHeader } from '../components/platform/PlatformOverviewTabsHeader';
import { useWorkbuddyAiAccountStore } from '../stores/useWorkbuddyAiAccountStore';
import * as workbuddyAiService from '../services/workbuddyAiService';
import {
  WorkbuddyAccount,
  getWorkbuddyAccountDisplayEmail,
  getWorkbuddyPlanBadge,
  getWorkbuddyUsage,
  getWorkbuddyQuotaCategoryGroups,
} from '../types/workbuddy';
import { useProviderAccountsPage } from '../hooks/useProviderAccountsPage';
import {
  CodebuddySuiteAccountsSharedView,
  type CodebuddySuiteAccountsPlatformConfig,
} from '../components/codebuddy-suite/CodebuddySuiteAccountsSharedView';
import { WorkbuddyAiCheckinModal } from '../components/codebuddy-suite/CodebuddySuiteCheckinModal';

const WORKBUDDY_AI_FLOW_NOTICE_COLLAPSED_KEY = 'agtools.workbuddy_ai.flow_notice_collapsed';
const WORKBUDDY_AI_CURRENT_ACCOUNT_ID_KEY = 'agtools.workbuddy_ai.current_account_id';

function readWorkbuddyAiSummary(account: WorkbuddyAccount): {
  remain: number;
  total: number;
  badge: string | null;
} | null {
  const qr = account.quota_raw as Record<string, unknown> | undefined;
  const userResource = qr?.userResource as Record<string, unknown> | undefined;
  const data = userResource?.data as Record<string, unknown> | undefined;
  const summary = data?.resourceSummary as Record<string, unknown> | undefined;
  if (!summary) return null;
  const pkgs = Array.isArray(summary.Packages) ? summary.Packages : [];
  let remain = 0;
  let total = 0;
  for (const item of pkgs) {
    const rec = item as Record<string, unknown>;
    const r = Number(rec.CycleRemainCapacity ?? 0);
    const t = Number(rec.CycleTotalCapacity ?? 0);
    if (Number.isFinite(r)) remain += r;
    if (Number.isFinite(t)) total += t;
  }
  const subName =
    typeof summary.SubscriptionPackageName === 'string' && summary.SubscriptionPackageName.trim()
      ? summary.SubscriptionPackageName.trim().toUpperCase()
      : null;
  const badge =
    subName ?? (summary.IsPaidUser === true ? 'PRO' : summary.IsPaidUser === false ? 'FREE' : null);
  return { remain, total, badge };
}

const workbuddyAiPlatformConfig: CodebuddySuiteAccountsPlatformConfig<WorkbuddyAccount> = {
  pageClassName: 'workbuddy-accounts-page',
  quickSettingsType: 'workbuddy_ai',
  searchPlaceholderKey: 'workbuddyAi.search',
  searchPlaceholderDefault: 'Search WorkBuddy AI accounts...',
  flowNotice: {
    titleKey: 'workbuddyAi.flowNotice.title',
    titleDefault: 'WorkBuddy AI (International) Account Notes (click to toggle)',
    descKey: 'workbuddyAi.flowNotice.desc',
    descDefault:
      'Switching accounts reads local WorkBuddy AI auth storage and remaps local sessions when enabled. All data stays local.',
    permissionKey: 'workbuddyAi.flowNotice.permission',
    permissionDefault:
      'Local scope: reads/writes workbuddy-desktop-ai.info and optionally remaps local workbuddy.db sessions.',
    networkKey: 'workbuddyAi.flowNotice.network',
    networkDefault:
      'Network scope: OAuth sign-in, token renewal, quota refresh, and check-in connect directly to www.workbuddy.ai.',
  },
  noAccountsKey: 'workbuddyAi.noAccounts',
  noAccountsDefault: 'No WorkBuddy AI accounts yet',
  addAccountTitleKey: 'workbuddyAi.addAccount',
  addAccountTitleDefault: 'Add WorkBuddy AI account',
  oauthDescKey: 'workbuddyAi.oauthDesc',
  oauthDescDefault: 'Click below to open the WorkBuddy AI authorization page in your browser.',
  oauthFeatureCardClassName: 'workbuddy-oauth-feature-card',
  oauthFeatureTitleKey: 'workbuddyAi.oauthFeature.title',
  oauthFeatureTitleDefault: 'Official WorkBuddy AI Sign-in',
  oauthFeatureItem1Key: 'workbuddyAi.oauthFeature.signIn',
  oauthFeatureItem1Default: 'Complete OAuth in the browser to add an international WorkBuddy AI account.',
  oauthFeatureItem2Key: 'workbuddyAi.oauthFeature.switch',
  oauthFeatureItem2Default: 'Switch desktop accounts in one click with optional local session sharing.',
  oauthFeatureItem3Key: 'workbuddyAi.oauthFeature.credits',
  oauthFeatureItem3Default: 'Track credit usage, refresh tokens, and claim daily check-ins.',
  oauthUrlInputPlaceholderKey: 'workbuddy.oauthUrlInputPlaceholder',
  oauthUrlInputPlaceholderDefault: 'Authorization URL',
  oauthWaitingKey: 'workbuddy.oauthWaiting',
  oauthWaitingDefault: 'Waiting for authorization...',
  tokenDescKey: 'workbuddyAi.tokenDesc',
  tokenDescDefault: 'Paste your WorkBuddy AI access token:',
  importLocalDescKey: 'workbuddyAi.importDesc',
  importLocalDescDefault: 'Import from the local WorkBuddy AI client or a JSON backup.',
  importLocalClientKey: 'workbuddyAi.importClient',
  importLocalClientDefault: 'Import from local WorkBuddy AI',
  getDisplayEmail: (account) => getWorkbuddyAccountDisplayEmail(account),
  getPlanBadge: (account) => readWorkbuddyAiSummary(account)?.badge ?? getWorkbuddyPlanBadge(account),
  getUsage: (account) => getWorkbuddyUsage(account),
  getQuotaGroups: (account, t) => getWorkbuddyQuotaCategoryGroups(account, t),
  hasQuotaData: (account, groups) =>
    Boolean(readWorkbuddyAiSummary(account)) || groups.some((g) => g.items.length > 0),
  usagePrefix: 'workbuddy',
  quotaPrefix: 'workbuddy',
  tableUsageClassName: 'workbuddy-table-usage',
  CheckinModal: WorkbuddyAiCheckinModal,
};

export function WorkbuddyAiAccountsPage() {
  const store = useWorkbuddyAiAccountStore();

  const page = useProviderAccountsPage<WorkbuddyAccount>({
    platformKey: 'WorkBuddy AI',
    oauthLogPrefix: 'WorkbuddyAiOAuth',
    flowNoticeCollapsedKey: WORKBUDDY_AI_FLOW_NOTICE_COLLAPSED_KEY,
    currentAccountIdKey: WORKBUDDY_AI_CURRENT_ACCOUNT_ID_KEY,
    exportFilePrefix: 'workbuddy_ai_accounts',
    oauthTabKeys: ['oauth'],
    store: {
      accounts: store.accounts,
      currentAccountId: store.currentAccountId,
      loading: store.loading,
      error: store.error,
      fetchAccounts: store.fetchAccounts,
      fetchCurrentAccountId: store.fetchCurrentAccountId,
      deleteAccounts: store.deleteAccounts,
      refreshToken: store.refreshToken,
      refreshAllTokens: store.refreshAllTokens,
      setCurrentAccountId: store.setCurrentAccountId,
      updateAccountTags: store.updateAccountTags,
    },
    oauthService: {
      startLogin: workbuddyAiService.startWorkbuddyAiOAuthLogin,
      completeLogin: workbuddyAiService.completeWorkbuddyAiOAuthLogin,
      cancelLogin: workbuddyAiService.cancelWorkbuddyAiOAuthLogin,
    },
    dataService: {
      importFromJson: workbuddyAiService.importWorkbuddyAiFromJson,
      importFromLocal: workbuddyAiService.importWorkbuddyAiFromLocal,
      addWithToken: workbuddyAiService.addWorkbuddyAiAccountWithToken,
      exportAccounts: workbuddyAiService.exportWorkbuddyAiAccounts,
      injectToVSCode: workbuddyAiService.switchWorkbuddyAiAccount,
    },
    getDisplayEmail: (account) => getWorkbuddyAccountDisplayEmail(account),
  });

  return (
    <div className="ghcp-accounts-page workbuddy-accounts-page workbuddy-ai-accounts-page">
      <PlatformOverviewTabsHeader platform="workbuddy_ai" active="overview" tabs={['overview']} />
      <CodebuddySuiteAccountsSharedView
        accounts={store.accounts}
        loading={store.loading}
        page={page}
        platformConfig={workbuddyAiPlatformConfig}
        onRefreshAccounts={store.fetchAccounts}
      />
    </div>
  );
}
