import { invoke } from '@tauri-apps/api/core';
import type {
  WorkbuddyAutoCheckinConfig,
  WorkbuddyAutoCheckinCycleResult,
  WorkbuddyAutoCheckinLogRecord,
} from './workbuddyAutoCheckinService';

export const DEFAULT_WORKBUDDY_AI_AUTO_CHECKIN_CONFIG: WorkbuddyAutoCheckinConfig = {
  enabled: true,
  startTime: '06:00',
  endTime: '12:00',
};

const CONFIG_KEY = 'agtools.workbuddy_ai.auto_checkin_config';
export const WORKBUDDY_AI_AUTO_CHECKIN_CONFIG_CHANGED_EVENT =
  'workbuddy-ai-auto-checkin-config-changed';
export const WORKBUDDY_AI_AUTO_CHECKIN_LOGS_CHANGED_EVENT =
  'workbuddy-ai-auto-checkin-logs-changed';

let cachedConfig: WorkbuddyAutoCheckinConfig | null = null;

function isValidTime(time: unknown): time is string {
  return typeof time === 'string' && /^([01]\d|2[0-3]):[0-5]\d$/.test(time);
}

function cacheConfigLocally(config: WorkbuddyAutoCheckinConfig, emitChange = false): void {
  cachedConfig = config;
  if (typeof window === 'undefined') {
    return;
  }
  try {
    localStorage.setItem(CONFIG_KEY, JSON.stringify(config));
    if (emitChange) {
      window.dispatchEvent(new Event(WORKBUDDY_AI_AUTO_CHECKIN_CONFIG_CHANGED_EVENT));
    }
  } catch (err) {
    console.warn('[WorkbuddyAiAutoCheckin] 本地缓存保存失败:', err);
  }
}

export async function getWorkbuddyAiAutoCheckinConfigAsync(): Promise<WorkbuddyAutoCheckinConfig> {
  try {
    const config = await invoke<WorkbuddyAutoCheckinConfig>('get_workbuddy_ai_auto_checkin_config');
    cacheConfigLocally(config);
    return config;
  } catch (err) {
    console.warn('[WorkbuddyAiAutoCheckin] 从 Rust 端获取配置失败，使用本地缓存或默认值:', err);
    return getWorkbuddyAiAutoCheckinConfig();
  }
}

export function getWorkbuddyAiAutoCheckinConfig(): WorkbuddyAutoCheckinConfig {
  if (cachedConfig) {
    return cachedConfig;
  }
  if (typeof window === 'undefined') {
    return DEFAULT_WORKBUDDY_AI_AUTO_CHECKIN_CONFIG;
  }
  try {
    const raw = localStorage.getItem(CONFIG_KEY);
    if (!raw) {
      return DEFAULT_WORKBUDDY_AI_AUTO_CHECKIN_CONFIG;
    }
    const parsed = JSON.parse(raw);
    const config: WorkbuddyAutoCheckinConfig = {
      enabled: typeof parsed.enabled === 'boolean' ? parsed.enabled : true,
      startTime: isValidTime(parsed.startTime) ? parsed.startTime : '06:00',
      endTime: isValidTime(parsed.endTime) ? parsed.endTime : '12:00',
      lastCheckedDate: typeof parsed.lastCheckedDate === 'string' ? parsed.lastCheckedDate : undefined,
      accountSchedules:
        typeof parsed.accountSchedules === 'object' && parsed.accountSchedules !== null
          ? parsed.accountSchedules
          : undefined,
    };
    cachedConfig = config;
    return config;
  } catch {
    return DEFAULT_WORKBUDDY_AI_AUTO_CHECKIN_CONFIG;
  }
}

export async function saveWorkbuddyAiAutoCheckinConfigAsync(
  config: WorkbuddyAutoCheckinConfig,
): Promise<void> {
  if (typeof window === 'undefined') {
    cacheConfigLocally(config);
    return;
  }
  await invoke('save_workbuddy_ai_auto_checkin_config', { config });
  cacheConfigLocally(config, true);
}

export async function getWorkbuddyAiAutoCheckinLogsAsync(): Promise<
  WorkbuddyAutoCheckinLogRecord[]
> {
  return await invoke<WorkbuddyAutoCheckinLogRecord[]>('get_workbuddy_ai_auto_checkin_logs');
}

export async function clearWorkbuddyAiAutoCheckinLogs(): Promise<void> {
  await invoke('clear_workbuddy_ai_auto_checkin_logs');
}

export async function runWorkbuddyAiAutoCheckinCycleIfNeeded(
  force = false,
): Promise<WorkbuddyAutoCheckinCycleResult> {
  const res = await invoke<string>('run_workbuddy_ai_auto_checkin_now', { force });
  if (res === 'already_running') {
    return 'waiting';
  }
  if (res === 'disabled' || res === 'waiting' || res === 'completed' || res === 'retry') {
    return res as WorkbuddyAutoCheckinCycleResult;
  }
  return 'completed';
}
