import type { TFunction } from 'i18next';
import type { AgQuotaDisplayItem } from '../presentation/platformAccountPresentation';
import { formatResetTimeDisplay, getQuotaClass } from '../utils/account';

interface Props {
  items: AgQuotaDisplayItem[];
  isList?: boolean;
  t: TFunction;
}

export function AntigravityQuotaSection({ items, isList = false, t }: Props) {
  if (items.length === 0) {
    return (
      <div className="quota-empty" style={{ gridColumn: '1 / -1', textAlign: 'center' }}>
        {t('overview.noQuotaData')}
      </div>
    );
  }

  const renderBar = (key: string, label: string, item?: AgQuotaDisplayItem) => {
    const percentage = item?.percentage;
    const quotaClass = percentage == null ? '' : getQuotaClass(percentage);
    const resetLabel = item?.resetTime ? formatResetTimeDisplay(item.resetTime, t) : '';
    return (
      <div key={key} className={isList ? 'quota-item' : 'quota-compact-item'}>
        <div className={isList ? 'quota-header' : 'quota-compact-header'}>
          <span
            className={isList ? 'quota-name' : 'model-label'}
            title={label}
            style={{ minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}
          >
            {label}
          </span>
          <span
            className={`${isList ? 'quota-value' : 'model-pct'} ${quotaClass}`}
            title={percentage == null ? t('overview.noQuotaData') : undefined}
            style={{ flexShrink: 0, marginLeft: 4 }}
          >
            {percentage == null ? '—' : `${percentage}%`}
          </span>
        </div>
        <div className={isList ? 'quota-progress-track' : 'quota-compact-bar-track'}>
          {percentage != null && (
            <div
              className={`${isList ? 'quota-progress-bar' : 'quota-compact-bar'} ${quotaClass}`}
              style={{ width: `${percentage}%` }}
            />
          )}
        </div>
        {(isList || resetLabel) && (
          <div className={isList ? 'quota-footer' : undefined}>
            <span
              className={isList ? 'quota-reset' : 'quota-compact-reset'}
              title={resetLabel || undefined}
            >
              {resetLabel || '\u00A0'}
            </span>
          </div>
        )}
      </div>
    );
  };

  const bucketKeys = new Set(['claude:5h', 'claude:weekly', 'gemini:5h', 'gemini:weekly']);
  const claudeFiveHour = items.find((item) => item.key === 'claude:5h');
  const claudeWeekly = items.find((item) => item.key === 'claude:weekly');
  const geminiFiveHour = items.find((item) => item.key === 'gemini:5h');
  const geminiWeekly = items.find((item) => item.key === 'gemini:weekly');
  const hasClaude = Boolean(claudeFiveHour || claudeWeekly);
  return (
    <>
      {items.some((item) => item.stale) && (
        <div className="quota-empty" style={{ gridColumn: '1 / -1' }}>
          {t('common.shared.quota.cachedRefreshFailed')}
        </div>
      )}
      {hasClaude && (
        <div className="quota-column">
          <div className="quota-column-title">Claude</div>
          {claudeFiveHour && renderBar(claudeFiveHour.key, '5h', claudeFiveHour)}
          {claudeWeekly && renderBar(
            claudeWeekly.key, t('common.quota.weeklyWindow'), claudeWeekly,
          )}
        </div>
      )}
      {(hasClaude || geminiFiveHour || geminiWeekly) && (
        <div className="quota-column" style={hasClaude ? undefined : { gridColumn: '1 / -1' }}>
          <div className="quota-column-title">Gemini</div>
          {renderBar('gemini:5h', '5h', geminiFiveHour)}
          {renderBar('gemini:weekly', t('common.quota.weeklyWindow'), geminiWeekly)}
        </div>
      )}
      {items.filter((item) => !bucketKeys.has(item.key)).map((item) => (
        <div key={item.key} className="quota-column">
          {renderBar(item.key, item.label, item)}
        </div>
      ))}
    </>
  );
}
