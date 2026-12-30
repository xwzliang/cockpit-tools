import { invoke } from '@tauri-apps/api/core';
import type {
  SshAntigravitySyncResult,
  SshCodexSyncResult,
  SshServer,
  SshServerDraft,
  SshServerList,
  SshWorkbuddySyncResult,
} from '../types/sshServer';

function toServer(draft: SshServerDraft): SshServer {
  return {
    id: draft.id ?? '',
    name: draft.name,
    host: draft.host,
    port: draft.port ?? 22,
    username: draft.username,
    codex_home: draft.codex_home?.trim() || '~/.codex',
    antigravity_home: draft.antigravity_home?.trim() || '~/.gemini',
    workbuddy_home: draft.workbuddy_home?.trim() || '',
    workbuddy_ai_home: draft.workbuddy_ai_home?.trim() || '',
    auth: draft.auth,
    sync_on_codex_switch: draft.sync_on_codex_switch ?? true,
    sync_on_antigravity_switch: draft.sync_on_antigravity_switch ?? false,
    sync_on_workbuddy_switch: draft.sync_on_workbuddy_switch ?? false,
    sync_on_workbuddy_ai_switch: draft.sync_on_workbuddy_ai_switch ?? false,
    antigravity_account_policy: draft.antigravity_account_policy,
    created_at: 0,
    updated_at: 0,
    last_sync: null,
    last_antigravity_sync: null,
    last_workbuddy_sync: null,
    last_workbuddy_ai_sync: null,
  };
}

export async function listSshServers(): Promise<SshServerList> {
  return await invoke('list_ssh_servers');
}

export async function upsertSshServer(draft: SshServerDraft): Promise<SshServerList> {
  return await invoke('upsert_ssh_server', { server: toServer(draft) });
}

export async function deleteSshServer(serverId: string): Promise<SshServerList> {
  return await invoke('delete_ssh_server', { serverId });
}

export async function selectSshServer(
  serverId: string | null,
  platform: 'codex' | 'antigravity' | 'workbuddy' | 'workbuddy_ai' = 'codex',
): Promise<SshServerList> {
  return await invoke('select_ssh_server', { serverId, platform });
}

export async function testSshServerConnection(serverId: string): Promise<string> {
  return await invoke('test_ssh_server_connection', { serverId });
}

export async function syncCurrentCodexAccountToSshServer(
  serverId?: string | null,
): Promise<SshCodexSyncResult> {
  return await invoke('sync_current_codex_account_to_ssh_server', {
    serverId: serverId ?? null,
  });
}

export async function syncCurrentAntigravityAccountToSshServer(
  serverId?: string | null,
): Promise<SshAntigravitySyncResult> {
  return await invoke('sync_current_antigravity_account_to_ssh_server', {
    serverId: serverId ?? null,
  });
}

export async function syncAntigravityAccountToSshServer(
  serverId: string,
  accountId: string,
): Promise<SshAntigravitySyncResult> {
  return await invoke('sync_antigravity_account_to_ssh_server', {
    serverId,
    accountId,
  });
}

export async function syncCurrentWorkbuddyAccountToSshServer(
  serverId?: string | null,
): Promise<SshWorkbuddySyncResult> {
  return await invoke('sync_current_workbuddy_account_to_ssh_server', {
    serverId: serverId ?? null,
  });
}

export async function syncWorkbuddyAccountToSshServer(
  serverId: string,
  accountId: string,
): Promise<SshWorkbuddySyncResult> {
  return await invoke('sync_workbuddy_account_to_ssh_server', {
    serverId,
    accountId,
  });
}

export async function syncCurrentWorkbuddyAiAccountToSshServer(
  serverId?: string | null,
): Promise<SshWorkbuddySyncResult> {
  return await invoke('sync_current_workbuddy_ai_account_to_ssh_server', {
    serverId: serverId ?? null,
  });
}

export async function syncWorkbuddyAiAccountToSshServer(
  serverId: string,
  accountId: string,
): Promise<SshWorkbuddySyncResult> {
  return await invoke('sync_workbuddy_ai_account_to_ssh_server', {
    serverId,
    accountId,
  });
}

export async function listSshConfigHosts(): Promise<string[]> {
  return await invoke('list_ssh_config_hosts');
}
