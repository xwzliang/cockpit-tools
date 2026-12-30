import { create } from 'zustand';
import * as sshServerService from '../services/sshServerService';
import type {
  SshAntigravitySyncResult,
  SshCodexSyncResult,
  SshServer,
  SshServerDraft,
  SshWorkbuddySyncResult,
} from '../types/sshServer';

interface SshServerState {
  servers: SshServer[];
  selectedServerId: string | null;
  selectedAntigravityServerId: string | null;
  selectedWorkbuddyServerId: string | null;
  selectedWorkbuddyAiServerId: string | null;
  loading: boolean;
  error: string | null;
  lastSyncResult: SshCodexSyncResult | null;
  lastAntigravitySyncResult: SshAntigravitySyncResult | null;
  lastWorkbuddySyncResult: SshWorkbuddySyncResult | null;
  lastWorkbuddyAiSyncResult: SshWorkbuddySyncResult | null;
  fetchServers: () => Promise<void>;
  upsertServer: (draft: SshServerDraft) => Promise<void>;
  deleteServer: (serverId: string) => Promise<void>;
  selectServer: (serverId: string | null, platform?: 'codex' | 'antigravity' | 'workbuddy' | 'workbuddy_ai') => Promise<void>;
  testConnection: (serverId: string) => Promise<string>;
  syncNow: (serverId?: string | null) => Promise<SshCodexSyncResult>;
  syncAntigravityNow: (serverId?: string | null) => Promise<SshAntigravitySyncResult>;
  syncAntigravityAccount: (serverId: string, accountId: string) => Promise<SshAntigravitySyncResult>;
  syncWorkbuddyNow: (serverId?: string | null) => Promise<SshWorkbuddySyncResult>;
  syncWorkbuddyAccount: (serverId: string, accountId: string) => Promise<SshWorkbuddySyncResult>;
  syncWorkbuddyAiNow: (serverId?: string | null) => Promise<SshWorkbuddySyncResult>;
  syncWorkbuddyAiAccount: (serverId: string, accountId: string) => Promise<SshWorkbuddySyncResult>;
  applySyncResult: (result: SshCodexSyncResult) => void;
  applyAntigravitySyncResult: (result: SshAntigravitySyncResult) => void;
  applyWorkbuddySyncResult: (result: SshWorkbuddySyncResult) => void;
  applyWorkbuddyAiSyncResult: (result: SshWorkbuddySyncResult) => void;
}

function selectedIdFromList(selectedServerId: string | null, servers: SshServer[]) {
  return selectedServerId && servers.some((server) => server.id === selectedServerId)
    ? selectedServerId
    : null;
}

export const useSshServerStore = create<SshServerState>((set, get) => ({
  servers: [],
  selectedServerId: null,
  selectedAntigravityServerId: null,
  selectedWorkbuddyServerId: null,
  selectedWorkbuddyAiServerId: null,
  loading: false,
  error: null,
  lastSyncResult: null,
  lastAntigravitySyncResult: null,
  lastWorkbuddySyncResult: null,
  lastWorkbuddyAiSyncResult: null,

  fetchServers: async () => {
    set({ loading: true, error: null });
    try {
      const list = await sshServerService.listSshServers();
      set({
        servers: list.servers,
        selectedServerId: selectedIdFromList(list.selected_server_id, list.servers),
        selectedAntigravityServerId: selectedIdFromList(list.selected_antigravity_server_id, list.servers),
        selectedWorkbuddyServerId: selectedIdFromList(list.selected_workbuddy_server_id ?? null, list.servers),
        selectedWorkbuddyAiServerId: selectedIdFromList(list.selected_workbuddy_ai_server_id ?? null, list.servers),
        loading: false,
      });
    } catch (error) {
      set({ error: String(error), loading: false });
    }
  },

  upsertServer: async (draft) => {
    const list = await sshServerService.upsertSshServer(draft);
    set({
      servers: list.servers,
      selectedServerId: selectedIdFromList(list.selected_server_id, list.servers),
      selectedAntigravityServerId: selectedIdFromList(list.selected_antigravity_server_id, list.servers),
      selectedWorkbuddyServerId: selectedIdFromList(list.selected_workbuddy_server_id ?? null, list.servers),
      selectedWorkbuddyAiServerId: selectedIdFromList(list.selected_workbuddy_ai_server_id ?? null, list.servers),
      error: null,
    });
  },

  deleteServer: async (serverId) => {
    const list = await sshServerService.deleteSshServer(serverId);
    set({
      servers: list.servers,
      selectedServerId: selectedIdFromList(list.selected_server_id, list.servers),
      selectedAntigravityServerId: selectedIdFromList(list.selected_antigravity_server_id, list.servers),
      selectedWorkbuddyServerId: selectedIdFromList(list.selected_workbuddy_server_id ?? null, list.servers),
      selectedWorkbuddyAiServerId: selectedIdFromList(list.selected_workbuddy_ai_server_id ?? null, list.servers),
      error: null,
    });
  },

  selectServer: async (serverId, platform) => {
    const list = await sshServerService.selectSshServer(serverId, platform);
    set({
      servers: list.servers,
      selectedServerId: selectedIdFromList(list.selected_server_id, list.servers),
      selectedAntigravityServerId: selectedIdFromList(list.selected_antigravity_server_id, list.servers),
      selectedWorkbuddyServerId: selectedIdFromList(list.selected_workbuddy_server_id ?? null, list.servers),
      selectedWorkbuddyAiServerId: selectedIdFromList(list.selected_workbuddy_ai_server_id ?? null, list.servers),
      error: null,
    });
  },

  testConnection: async (serverId) => sshServerService.testSshServerConnection(serverId),

  syncNow: async (serverId) => {
    const result = await sshServerService.syncCurrentCodexAccountToSshServer(
      serverId ?? get().selectedServerId,
    );
    get().applySyncResult(result);
    void get().fetchServers();
    return result;
  },

  syncAntigravityNow: async (serverId) => {
    const result = await sshServerService.syncCurrentAntigravityAccountToSshServer(
      serverId ?? get().selectedAntigravityServerId,
    );
    get().applyAntigravitySyncResult(result);
    void get().fetchServers();
    return result;
  },

  syncAntigravityAccount: async (serverId, accountId) => {
    const result = await sshServerService.syncAntigravityAccountToSshServer(
      serverId,
      accountId,
    );
    get().applyAntigravitySyncResult(result);
    void get().fetchServers();
    return result;
  },

  syncWorkbuddyNow: async (serverId) => {
    const result = await sshServerService.syncCurrentWorkbuddyAccountToSshServer(
      serverId ?? get().selectedWorkbuddyServerId,
    );
    get().applyWorkbuddySyncResult(result);
    void get().fetchServers();
    return result;
  },

  syncWorkbuddyAccount: async (serverId, accountId) => {
    const result = await sshServerService.syncWorkbuddyAccountToSshServer(
      serverId,
      accountId,
    );
    get().applyWorkbuddySyncResult(result);
    void get().fetchServers();
    return result;
  },

  syncWorkbuddyAiNow: async (serverId) => {
    const result = await sshServerService.syncCurrentWorkbuddyAiAccountToSshServer(
      serverId ?? get().selectedWorkbuddyAiServerId,
    );
    get().applyWorkbuddyAiSyncResult(result);
    void get().fetchServers();
    return result;
  },

  syncWorkbuddyAiAccount: async (serverId, accountId) => {
    const result = await sshServerService.syncWorkbuddyAiAccountToSshServer(
      serverId,
      accountId,
    );
    get().applyWorkbuddyAiSyncResult(result);
    void get().fetchServers();
    return result;
  },

  applySyncResult: (result) => {
    set((state) => ({
      lastSyncResult: result,
      servers: state.servers.map((server) =>
        server.id === result.server_id
          ? {
              ...server,
              last_sync: {
                account_id: result.account_id,
                account_email: result.account_email,
                token_generation: result.token_generation,
                bundle_hash: result.bundle_hash,
                synced_at: result.synced_at,
                verified: result.verified,
                error: result.error,
              },
            }
          : server,
      ),
    }));
  },

  applyAntigravitySyncResult: (result) => {
    set((state) => ({
      lastAntigravitySyncResult: result,
      servers: state.servers.map((server) =>
        server.id === result.server_id
          ? {
              ...server,
              last_antigravity_sync: {
                account_id: result.account_id,
                account_email: result.account_email,
                bundle_hash: result.bundle_hash,
                synced_at: result.synced_at,
                verified: result.verified,
                error: result.error,
              },
            }
          : server,
      ),
    }));
  },

  applyWorkbuddySyncResult: (result) => {
    set((state) => ({
      lastWorkbuddySyncResult: result,
      servers: state.servers.map((server) =>
        server.id === result.server_id
          ? {
              ...server,
              last_workbuddy_sync: {
                account_id: result.account_id,
                account_email: result.account_email,
                bundle_hash: result.bundle_hash,
                synced_at: result.synced_at,
                verified: result.verified,
                error: result.error,
              },
            }
          : server,
      ),
    }));
  },

  applyWorkbuddyAiSyncResult: (result) => {
    set((state) => ({
      lastWorkbuddyAiSyncResult: result,
      servers: state.servers.map((server) =>
        server.id === result.server_id
          ? {
              ...server,
              last_workbuddy_ai_sync: {
                account_id: result.account_id,
                account_email: result.account_email,
                bundle_hash: result.bundle_hash,
                synced_at: result.synced_at,
                verified: result.verified,
                error: result.error,
              },
            }
          : server,
      ),
    }));
  },
}));
