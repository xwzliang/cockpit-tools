import { useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { useTranslation } from 'react-i18next';
import { AlertTriangle } from 'lucide-react';
import { useAccountStore } from '../stores/useAccountStore';
import { verificationNoticeKey, verificationNotices } from '../utils/antigravityVerificationNotices';
import './AntigravityVerificationBanner.css';

const STORAGE_KEY = 'cockpit.antigravity.dismissed-verification-notices';

export function AntigravityVerificationBanner() {
  const { t } = useTranslation();
  const accounts = useAccountStore(state => state.accounts);
  const [dismissed, setDismissed] = useState<string[]>(() => {
    try {
      const value: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) || '[]');
      return Array.isArray(value) ? value.filter((item): item is string => typeof item === 'string') : [];
    } catch { return []; }
  });

  useEffect(() => {
    const refresh = () => { void useAccountStore.getState().fetchAccounts(); };
    refresh();
    const unlisten = listen('accounts:refresh', refresh);
    return () => { void unlisten.then(stop => stop()).catch(() => {}); };
  }, []);

  const dismiss = (key: string) => {
    setDismissed(previous => {
      const next = [...new Set([...previous, key])].slice(-200);
      try { localStorage.setItem(STORAGE_KEY, JSON.stringify(next)); } catch { /* Keep dismissal in memory. */ }
      return next;
    });
  };

  const notices = verificationNotices(accounts, dismissed);
  if (!notices.length) return null;
  return (
    <div className="antigravity-verification-banners" aria-live="polite">
      {notices.map(account => (
        <div className="antigravity-verification-banner" role="status" key={verificationNoticeKey(account)}>
          <AlertTriangle size={18} aria-hidden="true" />
          <span>{t('antigravity.verificationBanner.message', {
            defaultValue: 'Antigravity account {{account}} needs verification.',
            account: account.name ? `${account.name} (${account.email})` : account.email,
          })}</span>
          <button type="button" onClick={() => dismiss(verificationNoticeKey(account))}>
            {t('antigravity.verificationBanner.dismiss', 'Dismiss')}
          </button>
        </div>
      ))}
    </div>
  );
}
