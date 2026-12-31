import { useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { listen } from '@tauri-apps/api/event';
import { CalendarCheck, Settings2 } from 'lucide-react';
import {
  WORKBUDDY_AI_AUTO_CHECKIN_CONFIG_CHANGED_EVENT,
  WORKBUDDY_AI_AUTO_CHECKIN_LOGS_CHANGED_EVENT,
  clearWorkbuddyAiAutoCheckinLogs,
  getWorkbuddyAiAutoCheckinConfig,
  getWorkbuddyAiAutoCheckinConfigAsync,
  getWorkbuddyAiAutoCheckinLogsAsync,
  runWorkbuddyAiAutoCheckinCycleIfNeeded,
  saveWorkbuddyAiAutoCheckinConfigAsync,
} from '../services/workbuddyAiAutoCheckinService';
import {
  WORKBUDDY_AUTO_CHECKIN_CONFIG_CHANGED_EVENT,
  WORKBUDDY_AUTO_CHECKIN_LOGS_CHANGED_EVENT,
  clearWorkbuddyAutoCheckinLogs,
  getWorkbuddyAutoCheckinConfig,
  getWorkbuddyAutoCheckinConfigAsync,
  getWorkbuddyAutoCheckinLogsAsync,
  runWorkbuddyAutoCheckinCycleIfNeeded,
  saveWorkbuddyAutoCheckinConfigAsync,
  type WorkbuddyAutoCheckinConfig,
} from '../services/workbuddyAutoCheckinService';
import {
  WorkbuddyAutoCheckinConfigModal,
  type WorkbuddyAutoCheckinConfigModalAdapter,
} from './codebuddy-suite/WorkbuddyAutoCheckinConfigModal';

interface WorkbuddyAutoCheckinQuickControlProps {
  platform: 'workbuddy' | 'workbuddy_ai';
}

const WORKBUDDY_AI_MODAL_ADAPTER: WorkbuddyAutoCheckinConfigModalAdapter = {
  logsChangedEvent: WORKBUDDY_AI_AUTO_CHECKIN_LOGS_CHANGED_EVENT,
  getLogs: getWorkbuddyAiAutoCheckinLogsAsync,
  clearLogs: clearWorkbuddyAiAutoCheckinLogs,
  runCycle: runWorkbuddyAiAutoCheckinCycleIfNeeded,
};

const WORKBUDDY_MODAL_ADAPTER: WorkbuddyAutoCheckinConfigModalAdapter = {
  logsChangedEvent: WORKBUDDY_AUTO_CHECKIN_LOGS_CHANGED_EVENT,
  getLogs: getWorkbuddyAutoCheckinLogsAsync,
  clearLogs: clearWorkbuddyAutoCheckinLogs,
  runCycle: runWorkbuddyAutoCheckinCycleIfNeeded,
};

export function WorkbuddyAutoCheckinQuickControl({
  platform,
}: WorkbuddyAutoCheckinQuickControlProps) {
  const { t } = useTranslation();
  const isAi = platform === 'workbuddy_ai';
  const eventName = isAi
    ? WORKBUDDY_AI_AUTO_CHECKIN_CONFIG_CHANGED_EVENT
    : WORKBUDDY_AUTO_CHECKIN_CONFIG_CHANGED_EVENT;
  const loadConfig = isAi ? getWorkbuddyAiAutoCheckinConfigAsync : getWorkbuddyAutoCheckinConfigAsync;
  const saveConfig = isAi ? saveWorkbuddyAiAutoCheckinConfigAsync : saveWorkbuddyAutoCheckinConfigAsync;
  const [config, setConfig] = useState<WorkbuddyAutoCheckinConfig>(() =>
    isAi ? getWorkbuddyAiAutoCheckinConfig() : getWorkbuddyAutoCheckinConfig(),
  );
  const [modalOpen, setModalOpen] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    const refresh = () => {
      void loadConfig().then((next) => {
        if (!disposed) setConfig(next);
      });
    };
    refresh();
    window.addEventListener(eventName, refresh);
    void listen(eventName, refresh)
      .then((stop) => {
        if (disposed) stop();
        else unlisten = stop;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
      window.removeEventListener(eventName, refresh);
    };
  }, [eventName, loadConfig]);

  const handleToggle = useCallback(
    async (enabled: boolean) => {
      if (busy) return;
      setBusy(true);
      const next: WorkbuddyAutoCheckinConfig = { ...config, enabled };
      try {
        await saveConfig(next);
        setConfig(next);
      } catch (err) {
        console.warn('[WorkbuddyAutoCheckinQuickControl] save failed:', err);
      } finally {
        setBusy(false);
      }
    },
    [busy, config, saveConfig],
  );

  const hintText = config.enabled
    ? t(
        'workbuddy.checkin.autoCheckinEnabledHint',
        '自动签到已开启：将在 {{start}} 至 {{end}} 随机签到（点击设置）',
        { start: config.startTime, end: config.endTime },
      )
    : t('workbuddy.checkin.autoCheckinDisabledHint', '自动签到未开启（点击设置）');

  return (
    <>
      <div className="qs-row" style={{ marginTop: 8 }}>
        <div className="qs-row-label">
          <CalendarCheck size={15} />
          <span>{t('workbuddy.checkin.autoCheckinLabel', '自动签到')}</span>
        </div>
        <div className="qs-row-control" style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
          <button
            type="button"
            className="btn btn-secondary icon-only"
            title={t('workbuddy.checkin.autoCheckinSettings', '自动签到设置')}
            aria-label={t('workbuddy.checkin.autoCheckinSettings', '自动签到设置')}
            onClick={() => setModalOpen(true)}
          >
            <Settings2 size={14} />
          </button>
          <label className="qs-switch">
            <input
              type="checkbox"
              checked={config.enabled}
              disabled={busy}
              onChange={(e) => void handleToggle(e.target.checked)}
            />
            <span className="qs-switch-slider" />
          </label>
        </div>
      </div>
      <div className="qs-hint">{hintText}</div>
      {modalOpen && (
        <WorkbuddyAutoCheckinConfigModal
          config={config}
          adapter={isAi ? WORKBUDDY_AI_MODAL_ADAPTER : WORKBUDDY_MODAL_ADAPTER}
          onSave={async (next) => {
            await saveConfig(next);
            setConfig(next);
          }}
          onClose={() => setModalOpen(false)}
        />
      )}
    </>
  );
}
