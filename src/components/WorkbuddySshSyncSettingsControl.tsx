import { useCallback, useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Server, Settings2 } from 'lucide-react';
import { useSshServerStore } from '../stores/useSshServerStore';
import { CodexSshSyncModal } from './codex/CodexSshSyncModal';

interface WorkbuddySshSyncSettingsControlProps {
  platform: 'workbuddy' | 'workbuddy_ai';
  variant?: 'quick' | 'settings';
}

export function WorkbuddySshSyncSettingsControl({
  platform,
  variant = 'quick',
}: WorkbuddySshSyncSettingsControlProps) {
  const { t } = useTranslation();
  const isAi = platform === 'workbuddy_ai';
  const label = isAi ? 'WorkBuddy AI' : 'WorkBuddy';
  const servers = useSshServerStore((s) => s.servers);
  const selectedServerId = useSshServerStore((s) =>
    isAi ? s.selectedWorkbuddyAiServerId : s.selectedWorkbuddyServerId,
  );
  const fetchServers = useSshServerStore((s) => s.fetchServers);
  const upsertServer = useSshServerStore((s) => s.upsertServer);
  const [modalOpen, setModalOpen] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    void fetchServers();
  }, [fetchServers]);

  const selectedServer = useMemo(
    () => servers.find((server) => server.id === selectedServerId) ?? null,
    [servers, selectedServerId],
  );

  const enabled = Boolean(
    selectedServer &&
      (isAi
        ? selectedServer.sync_on_workbuddy_ai_switch
        : selectedServer.sync_on_workbuddy_switch),
  );

  const openModal = useCallback(() => setModalOpen(true), []);
  const closeModal = useCallback(() => setModalOpen(false), []);

  const handleToggle = async (next: boolean) => {
    if (busy) return;
    if (next && !selectedServer) {
      setModalOpen(true);
      return;
    }
    if (!selectedServer) return;
    setBusy(true);
    try {
      await upsertServer({
        ...selectedServer,
        sync_on_workbuddy_switch: isAi ? selectedServer.sync_on_workbuddy_switch : next,
        sync_on_workbuddy_ai_switch: isAi ? next : selectedServer.sync_on_workbuddy_ai_switch,
      });
    } catch (error) {
      console.warn(`[${label} SSH] toggle sync failed:`, error);
    } finally {
      setBusy(false);
    }
  };

  const hintText =
    enabled && selectedServer
      ? t('antigravity.ssh.syncSwitchActive', '已启用 · {{name}}（{{user}}@{{host}}）', {
          name: selectedServer.name,
          user: selectedServer.username || selectedServer.host,
          host: selectedServer.host,
        })
      : `开启后配置 SSH 主机（支持 Windows / Linux / macOS）；${label} 切号时把当前账号同步到远端。`;

  if (variant === 'quick') {
    return (
      <>
        <div className="qs-row" style={{ marginTop: 8 }}>
          <div className="qs-row-label">
            <Server size={15} />
            <span>{t('antigravity.ssh.syncSwitch', '切号同步 SSH')}</span>
          </div>
          <div className="qs-row-control" style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
            <button
              type="button"
              className="btn btn-secondary icon-only"
              title={t('antigravity.ssh.configure', '配置')}
              aria-label={t('antigravity.ssh.configure', '配置')}
              onClick={openModal}
            >
              <Settings2 size={14} />
            </button>
            <label className="qs-switch">
              <input
                type="checkbox"
                checked={enabled}
                disabled={busy}
                onChange={(e) => void handleToggle(e.target.checked)}
              />
              <span className="qs-switch-slider" />
            </label>
          </div>
        </div>
        <div className="qs-hint">{hintText}</div>
        <CodexSshSyncModal platform={platform} open={modalOpen} onClose={closeModal} />
      </>
    );
  }

  return (
    <>
      <div className="settings-row">
        <div className="row-label">
          <div className="row-title">{t('antigravity.ssh.syncSwitch', '切号同步 SSH')}</div>
          <div className="row-desc">{hintText}</div>
        </div>
        <div className="row-control" style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
          <button type="button" className="btn btn-secondary" onClick={openModal}>
            <Settings2 size={14} />
            <span>{t('antigravity.ssh.configure', '配置')}</span>
          </button>
          <label className="switch">
            <input
              type="checkbox"
              checked={enabled}
              disabled={busy}
              onChange={(e) => void handleToggle(e.target.checked)}
            />
            <span className="slider" />
          </label>
        </div>
      </div>
      <CodexSshSyncModal platform={platform} open={modalOpen} onClose={closeModal} />
    </>
  );
}
