import { useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useTranslation } from 'react-i18next';
import { AlertTriangle } from 'lucide-react';
import './AntigravityVerificationBanner.css';

interface SwitchAccount { id: string; email: string; last_used: number }
interface SwitchState {
  pending: null | { id: string; account: SwitchAccount; target_email: string; reason: string; deadline: number };
  held_account: SwitchAccount | null;
}

export function AntigravitySwitchCountdown() {
  const { t } = useTranslation();
  const [state, setState] = useState<SwitchState>({ pending: null, held_account: null });
  const [now, setNow] = useState(Date.now());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const version = useRef(0);
  const changing = useRef(false);

  useEffect(() => {
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    const refresh = async () => {
      const requestVersion = version.current;
      try {
        if (!changing.current) {
          const next = await invoke<SwitchState>('antigravity_get_switch_countdown');
          if (!disposed && requestVersion === version.current) setState(next);
        }
      } catch (cause) {
        console.warn('Unable to read Antigravity switch countdown', cause);
      } finally {
        if (!disposed) { setNow(Date.now()); timer = setTimeout(refresh, 1000); }
      }
    };
    void refresh();
    return () => { disposed = true; clearTimeout(timer); };
  }, []);

  const change = async (command: string, args: Record<string, string>) => {
    changing.current = true;
    version.current += 1;
    setBusy(true);
    setError('');
    try { setState(await invoke<SwitchState>(command, args)); }
    catch (cause) { setError(String(cause)); }
    finally { changing.current = false; setBusy(false); }
  };

  const pending = state.pending;
  const held = state.held_account;
  if (!pending && !held && !error) return null;
  const seconds = pending ? Math.max(0, Math.ceil((pending.deadline * 1000 - now) / 1000)) : 0;
  return (
    <div className="antigravity-verification-banners">
      <div className="antigravity-verification-banner" role="status">
        <AlertTriangle size={18} aria-hidden="true" />
        <span>
          {pending && t('antigravity.switchCountdown.pending', {
            defaultValue: 'Switching from {{account}} to {{target}} in {{seconds}}s. {{reason}} Cancel to keep using this account.',
            account: pending.account.email, target: pending.target_email, seconds,
            reason: pending.reason === 'verification_required'
              ? t('antigravity.switchCountdown.verification', 'The current account needs verification.')
              : t('antigravity.switchCountdown.automatic', 'An automatic switch was triggered.'),
          })}
          {!pending && held && t('antigravity.switchCountdown.paused', {
            defaultValue: 'Automatic switching is paused for {{account}}. You can finish verification and continue using it. Resume automatic switching when ready.',
            account: held.email,
          })}
          {error && <span role="alert"> {error}</span>}
        </span>
        {pending && <button type="button" disabled={busy} onClick={() => void change('antigravity_cancel_pending_switch', { id: pending.id })}>
          {t('antigravity.switchCountdown.cancel', 'Cancel switch')}
        </button>}
        {!pending && held && <button type="button" disabled={busy} onClick={() => void change('antigravity_resume_auto_switch', { accountId: held.id })}>
          {t('antigravity.switchCountdown.resume', 'Resume automatic switching')}
        </button>}
      </div>
    </div>
  );
}
