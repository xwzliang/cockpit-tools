import type { PlatformId } from '../types/platform';

export type AntigravityRuntimeTarget = Extract<PlatformId, 'antigravity' | 'antigravity_ide'>;

export const ANTIGRAVITY_RUNTIME_TARGET_STORAGE_KEY = 'agtools.antigravity.runtime_target.v1';
export const ANTIGRAVITY_RUNTIME_TARGET_CHANGED_EVENT = 'agtools-antigravity-runtime-target-changed';
export const DEFAULT_ANTIGRAVITY_RUNTIME_TARGET: AntigravityRuntimeTarget = 'antigravity_ide';

export function isAntigravityRuntimeTarget(value: unknown): value is AntigravityRuntimeTarget {
  return value === 'antigravity' || value === 'antigravity_ide';
}

export function normalizeAntigravityRuntimeTarget(value: unknown): AntigravityRuntimeTarget {
  return isAntigravityRuntimeTarget(value) ? value : DEFAULT_ANTIGRAVITY_RUNTIME_TARGET;
}

export function getSavedAntigravityRuntimeTarget(): AntigravityRuntimeTarget | null {
  if (typeof window === 'undefined') return null;
  try {
    const value = window.localStorage.getItem(ANTIGRAVITY_RUNTIME_TARGET_STORAGE_KEY);
    return isAntigravityRuntimeTarget(value) ? value : null;
  } catch {
    return null;
  }
}

export function getAntigravityRuntimeTarget(): AntigravityRuntimeTarget {
  return getSavedAntigravityRuntimeTarget() ?? DEFAULT_ANTIGRAVITY_RUNTIME_TARGET;
}

// Only discover a default when no valid selection has been saved. Recheck after
// detection so even selecting the initial default explicitly wins the race.
export async function initializeAntigravityRuntimeTarget(
  detect: (target: AntigravityRuntimeTarget) => Promise<AntigravityRuntimeTarget>,
): Promise<void> {
  if (getSavedAntigravityRuntimeTarget() !== null) return;
  const preferred = await detect(getAntigravityRuntimeTarget());
  if (getSavedAntigravityRuntimeTarget() !== null) return;
  setAntigravityRuntimeTarget(preferred);
}

export function resolveAntigravityNavigationTarget(
  platformIds: readonly PlatformId[],
  defaultPlatformId: PlatformId | null,
  selected: AntigravityRuntimeTarget,
): PlatformId | undefined {
  const fallback = defaultPlatformId && platformIds.includes(defaultPlatformId)
    ? defaultPlatformId : platformIds[0];
  return isAntigravityRuntimeTarget(fallback) && platformIds.includes(selected)
    ? selected : fallback;
}

export function setAntigravityRuntimeTarget(target: AntigravityRuntimeTarget): void {
  if (typeof window === 'undefined') {
    return;
  }
  try {
    window.localStorage.setItem(ANTIGRAVITY_RUNTIME_TARGET_STORAGE_KEY, target);
  } catch {
    // ignore persistence failures
  }
  window.dispatchEvent(
    new CustomEvent(ANTIGRAVITY_RUNTIME_TARGET_CHANGED_EVENT, { detail: target }),
  );
}

export function setAntigravityRuntimeTargetFromPlatform(platformId: PlatformId): void {
  if (!isAntigravityRuntimeTarget(platformId)) {
    return;
  }
  setAntigravityRuntimeTarget(platformId);
}

