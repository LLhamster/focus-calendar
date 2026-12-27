import { invoke } from '@tauri-apps/api/core';
import type { Task } from './tasks';

export interface BacklogItem {
  item_id: string;
  title: string;
  note: string;
  status: 'open' | 'promoted' | 'archived';
  promoted_task_id: string | null;
  origin_device_id: string;
  revision: number;
  created_at_utc: number;
  updated_at_utc: number;
  deleted_at_utc: number | null;
}

export interface BacklogSyncSettings {
  sync_dir: string;
  last_synced_at: string | null;
  device_id: string;
}

export interface DetectedCloudFolder {
  provider: string;
  suggested_dir: string;
}

export interface BacklogSyncReport {
  channel: string;
  files_scanned: number;
  items_imported: number;
  items_updated: number;
  local_items_written: number;
  synced_at_utc: string;
}

export interface PromoteBacklogResult {
  item: BacklogItem;
  task: Task;
}

export const backlogService = {
  list: (includeClosed = false) =>
    invoke<BacklogItem[]>('list_backlog_items', { includeClosed }),
  create: (title: string, note = '') =>
    invoke<BacklogItem>('create_backlog_item', { input: { title, note } }),
  update: (item: BacklogItem, title: string, note: string) =>
    invoke<BacklogItem>('update_backlog_item', {
      itemId: item.item_id,
      revision: item.revision,
      input: { title, note },
    }),
  setStatus: (item: BacklogItem, status: 'open' | 'archived') =>
    invoke<BacklogItem>('set_backlog_status', {
      itemId: item.item_id,
      revision: item.revision,
      status,
    }),
  delete: (item: BacklogItem) =>
    invoke<void>('delete_backlog_item', {
      itemId: item.item_id,
      revision: item.revision,
    }),
  promote: (item: BacklogItem, targetMs: number, timeZone: string) =>
    invoke<PromoteBacklogResult>('promote_backlog_item', {
      itemId: item.item_id,
      revision: item.revision,
      targetMs,
      timeZone,
    }),
  syncSettings: () => invoke<BacklogSyncSettings>('backlog_sync_settings'),
  saveSyncDir: (syncDir: string) =>
    invoke<BacklogSyncSettings>('save_backlog_sync_dir', { syncDir }),
  detectCloudDirs: () => invoke<DetectedCloudFolder[]>('detect_cloud_sync_dirs'),
  syncFolder: (syncDir?: string) =>
    invoke<BacklogSyncReport>('sync_backlog_folder', { syncDir: syncDir ?? null }),
  syncGoogle: (accountId: string) =>
    invoke<BacklogSyncReport>('sync_backlog_google', { accountId }),
};
