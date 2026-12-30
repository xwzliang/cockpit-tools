import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';
import { Server, X } from 'lucide-react';
import { useEscClose } from '../../hooks/useEscClose';
import { CodexSshServersPanel } from './CodexSshServersPanel';

interface CodexSshSyncModalProps {
  open: boolean;
  platform?: 'codex' | 'antigravity' | 'workbuddy' | 'workbuddy_ai';
  onClose: () => void;
}

/**
 * Codex 切号 SSH 同步配置弹框。
 * 通过 portal 挂到 body，避免被快捷设置/设置页祖先 transform 限制宽度。
 * 仅可通过关闭按钮 / Esc 关闭（不点遮罩关闭）。
 */
export function CodexSshSyncModal({ open, onClose, platform = "codex" }: CodexSshSyncModalProps) {
  const { t } = useTranslation();
  useEscClose(open, onClose);

  if (!open || typeof document === 'undefined') return null;

  return createPortal(
    <div className="modal-overlay codex-ssh-sync-modal-overlay">
      <div
        className="modal-content codex-ssh-sync-modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="codex-ssh-sync-modal-title"
      >
        <div className="codex-ssh-sync-modal__header">
          <div className="codex-ssh-sync-modal__header-main">
            <div className="codex-ssh-sync-modal__icon" aria-hidden="true">
              <Server size={20} />
            </div>
            <div className="codex-ssh-sync-modal__titles">
              <h2 id="codex-ssh-sync-modal-title">
                {t('codex.ssh.modalTitle', 'SSH 同步配置')}
              </h2>
              <p className="codex-ssh-sync-modal__subtitle">
                {platform === 'workbuddy'
                  ? '配置 WorkBuddy 切号后自动同步的 SSH 主机（支持 Windows / Linux / macOS）。'
                  : platform === 'workbuddy_ai'
                    ? '配置 WorkBuddy AI 切号后自动同步的 SSH 主机（支持 Windows PowerShell 加密回写与重启）。'
                    : t(
                        platform === 'antigravity' ? 'antigravity.ssh.modalPolicyHint' : 'codex.ssh.modalHint',
                        platform === 'antigravity'
                          ? 'Choose whether each remote host follows the local account or rotates independently. Exclude accounts to reserve them for another machine.'
                          : '为需要同步的每台 SSH 主机开启「切号后自动同步」。所有开启的主机都会接收当前账号。',
                      )}
              </p>
            </div>
          </div>
          <button
            type="button"
            className="codex-ssh-sync-modal__close"
            onClick={onClose}
            title={t('common.close', '关闭')}
            aria-label={t('common.close', '关闭')}
          >
            <X size={16} />
          </button>
        </div>

        <div className="codex-ssh-sync-modal__body">
          <CodexSshServersPanel embedded platform={platform} />
        </div>

        <div className="codex-ssh-sync-modal__footer">
          <span className="codex-ssh-sync-modal__footer-hint">
            {t(
              'codex.ssh.footerHint',
              '保存后开关会点亮；关闭开关可随时停用自动同步。',
            )}
          </span>
          <button type="button" className="btn btn-primary" onClick={onClose}>
            {t('common.done', '完成')}
          </button>
        </div>
      </div>
    </div>,
    document.body,
  );
}
