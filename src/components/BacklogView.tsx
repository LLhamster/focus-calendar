import { useCallback, useEffect, useState, type FormEvent } from 'react';
import { isTauri } from '@tauri-apps/api/core';
import {
  backlogService,
  type BacklogItem,
  type BacklogSyncSettings,
  type DetectedCloudFolder,
} from '../services/backlog';
import { desktopService, type GoogleAccount } from '../services/reports';
import { Icon, More } from './Controls';
import { errorMessage, type Task } from '../services/tasks';

function formatCreatedAt(ms: number): string {
  try {
    return new Date(ms).toLocaleString('zh-CN', {
      month: 'numeric',
      day: 'numeric',
      hour: '2-digit',
      minute: '2-digit',
    });
  } catch {
    return '';
  }
}

export function BacklogView({
  timeZone,
  onPromoted,
  onCountChange,
  onGoToday,
}: {
  timeZone: string;
  onPromoted: (task: Task) => void;
  onCountChange: (openCount: number) => void;
  onGoToday: () => void;
}) {
  const [items, setItems] = useState<BacklogItem[]>([]);
  const [filter, setFilter] = useState<BacklogItem['status']>('open');
  const [noteOpen, setNoteOpen] = useState(false);
  const includeClosed = filter !== 'open';
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [syncBusy, setSyncBusy] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');

  // Quick capture form
  const [title, setTitle] = useState('');
  const [note, setNote] = useState('');

  // Inline promote form (explicit target duration required)
  const [promotingId, setPromotingId] = useState<string | null>(null);
  const [promoteMinutes, setPromoteMinutes] = useState('25');

  // Inline edit form
  const [editing, setEditing] = useState<BacklogItem | null>(null);
  const [editTitle, setEditTitle] = useState('');
  const [editNote, setEditNote] = useState('');

  // Sync settings & Google account
  const [syncSettings, setSyncSettings] = useState<BacklogSyncSettings | null>(null);
  const [syncDirDraft, setSyncDirDraft] = useState('');
  const [detectedDirs, setDetectedDirs] = useState<DetectedCloudFolder[]>([]);
  const [googleAccounts, setGoogleAccounts] = useState<GoogleAccount[]>([]);
  const [syncPanelOpen, setSyncPanelOpen] = useState(false);

  const loadAll = useCallback(async () => {
    if (!isTauri()) {
      setLoading(false);
      return;
    }
    setLoading(true);
    try {
      const [list, settings, detected, accounts] = await Promise.all([
        backlogService.list(includeClosed),
        backlogService.syncSettings(),
        backlogService.detectCloudDirs(),
        desktopService.listGoogleAccounts().catch(() => [] as GoogleAccount[]),
      ]);
      setItems(list);
      onCountChange(list.filter(i => i.status === 'open').length);
      setSyncSettings(settings);
      setSyncDirDraft(settings.sync_dir);
      setDetectedDirs(detected);
      setGoogleAccounts(accounts.filter(a => a.status !== 'signed_out'));
      setError('');
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setLoading(false);
    }
  }, [includeClosed, onCountChange]);

  const refreshListQuietly = useCallback(async () => {
    if (!isTauri()) return;
    try {
      const list = await backlogService.list(includeClosed);
      setItems(list);
      onCountChange(list.filter(i => i.status === 'open').length);
    } catch {
      /* ignore transient background refresh failure */
    }
  }, [includeClosed, onCountChange]);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  useEffect(() => {
    const onFocus = () => void refreshListQuietly();
    const onVisibility = () => {
      if (document.visibilityState === 'visible') {
        void refreshListQuietly();
      }
    };
    window.addEventListener('focus', onFocus);
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      window.removeEventListener('focus', onFocus);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [refreshListQuietly]);

  const autoSyncFolderIfConfigured = useCallback(async () => {
    if (!isTauri() || !syncSettings?.sync_dir.trim()) return;
    try {
      await backlogService.syncFolder();
    } catch {
      /* keep local operation responsive; manual sync surfaces details */
    }
  }, [syncSettings?.sync_dir]);

  async function handleCreate(event: FormEvent) {
    event.preventDefault();
    if (busy || !title.trim()) return;
    setBusy(true);
    setError('');
    setNotice('');
    try {
      await backlogService.create(title, note);
      setTitle('');
      setNote('');
      setNoteOpen(false);
      await autoSyncFolderIfConfigured();
      await loadAll();
      setNotice('已随手记入待计划池，空闲时再安排专注。');
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  async function handlePromote(item: BacklogItem) {
    if (busy) return;
    const mins = Number(promoteMinutes);
    const targetMs = Math.round(mins * 60_000);
    if (!Number.isSafeInteger(targetMs) || targetMs < 1 || targetMs > 86_400_000) {
      setError('请填写明确的目标时长（大于 0 且不超过 1440 分钟）。');
      return;
    }
    setBusy(true);
    setError('');
    setNotice('');
    try {
      const { task } = await backlogService.promote(item, targetMs, timeZone);
      setPromotingId(null);
      setPromoteMinutes('25');
      await autoSyncFolderIfConfigured();
      await loadAll();
      onPromoted(task);
      setNotice(`已加入今日专注（目标 ${mins} 分钟）。`);
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  async function handleSaveEdit(event: FormEvent) {
    event.preventDefault();
    if (!editing || busy) return;
    setBusy(true);
    setError('');
    setNotice('');
    try {
      await backlogService.update(editing, editTitle, editNote);
      setEditing(null);
      await autoSyncFolderIfConfigured();
      await loadAll();
      setNotice('已更新待计划条目。');
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  async function handleToggleArchive(item: BacklogItem) {
    if (busy) return;
    setBusy(true);
    setError('');
    setNotice('');
    try {
      const next = item.status === 'open' ? 'archived' : 'open';
      await backlogService.setStatus(item, next);
      await autoSyncFolderIfConfigured();
      await loadAll();
      setNotice(next === 'archived' ? '已标记掌握并归档。' : '已重新放回待计划池。');
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  async function handleDelete(item: BacklogItem) {
    if (busy) return;
    setBusy(true);
    setError('');
    setNotice('');
    try {
      await backlogService.delete(item);
      if (editing?.item_id === item.item_id) setEditing(null);
      if (promotingId === item.item_id) setPromotingId(null);
      await autoSyncFolderIfConfigured();
      await loadAll();
      setNotice('已从待计划池移除（同步后其他设备也会移除）。');
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  async function handleSaveAndSyncFolder(customDir?: string) {
    if (syncBusy) return;
    const dir = (customDir ?? syncDirDraft).trim();
    setSyncBusy(true);
    setError('');
    setNotice('');
    try {
      const saved = await backlogService.saveSyncDir(dir);
      setSyncSettings(saved);
      setSyncDirDraft(saved.sync_dir);
      if (dir) {
        const report = await backlogService.syncFolder(dir);
        await loadAll();
        setNotice(
          `目录同步完成：扫描 ${report.files_scanned} 台其他设备，新增 ${report.items_imported} 条、更新 ${report.items_updated} 条，已写入本机 ${report.local_items_written} 条。`,
        );
      } else {
        setNotice('已清空本地同步目录配置。');
      }
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setSyncBusy(false);
    }
  }

  async function handleSyncGoogle(accountId: string) {
    if (syncBusy) return;
    setSyncBusy(true);
    setError('');
    setNotice('');
    try {
      const report = await backlogService.syncGoogle(accountId);
      await loadAll();
      setNotice(
        `Google 云端同步完成：新增 ${report.items_imported} 条、更新 ${report.items_updated} 条、上传 ${report.local_items_written} 条。`,
      );
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setSyncBusy(false);
    }
  }

  const visible = items.filter(item => item.status === filter);
  const openCount = items.filter(i => i.status === 'open').length;

  return (
    <section className="backlog-view" aria-label="任务待计划池">
      <div className="row-between">
        <h1>待计划池</h1>
        <div className="utilities">
          <button className="plain" onClick={() => setSyncPanelOpen(!syncPanelOpen)}>
            <Icon name="sync" />{syncPanelOpen ? '收起同步设置' : '同步设置'}
          </button>
          {syncSettings?.sync_dir && (
            <button
              type="button"
              className="ink-button"
              disabled={syncBusy}
              onClick={() => void handleSaveAndSyncFolder(syncSettings.sync_dir)}
            >
              {syncBusy ? '同步中…' : '立即同步'}
            </button>
          )}
        </div>
      </div>

      {/* Quick Capture Card */}
      <form className="backlog-capture-card" onSubmit={handleCreate}>
        <fieldset disabled={busy || !isTauri()}>
          <div className="backlog-capture-row">
            <input
              type="text"
              required
              maxLength={200}
              value={title}
              onChange={e => setTitle(e.target.value)}
              placeholder="记下一个想法或待办"
              aria-label="待计划知识点"
            />
            <button type="button" className="plain" aria-label="添加备注" title="添加备注" aria-expanded={noteOpen} onClick={() => setNoteOpen(!noteOpen)}><Icon name="note" /></button>
            <button type="submit" className="ink-button" disabled={busy || !title.trim()}>
              {busy ? '记录中…' : '记录'}
            </button>
          </div>
          <textarea hidden={!noteOpen}
            className="backlog-note-input"
            maxLength={4000}
            value={note}
            onChange={e => setNote(e.target.value)}
            placeholder="选填：记录触发场景、报错片段或参考链接…"
            aria-label="选填备注"
          />
        </fieldset>
      </form>

      {error && (
        <p role="alert" className="error">
          {error}
        </p>
      )}
      {notice && (
        <div role="status" className="notice">
          <span>{notice}</span>
          {notice.includes('已加入今日专注') && (
            <button type="button" className="accent-text-button" onClick={onGoToday}>
              前往今日专注 →
            </button>
          )}
        </div>
      )}

      {/* Multi-device Sync Panel (Folder Sync incl. Google Drive + Google Cloud Direct) */}
      {syncPanelOpen && (
        <div className="tasks-section backlog-sync-card">
          <div className="tasks-toolbar">
            <div className="tasks-toolbar-left">
              <h2>多端同步（云盘目录 / 谷歌云）</h2>
            </div>
            {syncSettings?.last_synced_at && (
              <span className="view-note">
                上次同步：{new Date(syncSettings.last_synced_at).toLocaleString('zh-CN')}
              </span>
            )}
          </div>
          <p className="view-note">
            <strong>方案 1（同步目录，推荐）</strong>：选择 Google Drive（谷歌云盘桌面版）、OneDrive、iCloud Drive 或坚果云的本机同步文件夹。每台设备只写自己独立的 JSON 文件（<code>backlog-device-*.json</code>），零冲突、不损坏数据库。
          </p>

          {detectedDirs.length > 0 && (
            <div className="detected-cloud-row">
              <span className="view-note">检测到本机云盘：</span>
              {detectedDirs.map(item => (
                <button
                  key={item.suggested_dir}
                  type="button"
                  className="secondary"
                  disabled={syncBusy}
                  onClick={() => void handleSaveAndSyncFolder(item.suggested_dir)}
                  title={item.suggested_dir}
                >
                  使用 {item.provider}
                </button>
              ))}
            </div>
          )}

          <div className="backlog-sync-input-row">
            <input
              type="text"
              value={syncDirDraft}
              onChange={e => setSyncDirDraft(e.target.value)}
              placeholder="例如：G:\我的云端硬盘\FocusCalendarSync 或 C:\Users\你的用户名\OneDrive\FocusCalendarSync"
              aria-label="云盘同步目录绝对路径"
            />
            <button
              type="button"
              className="hero-btn-primary"
              disabled={syncBusy}
              onClick={() => void handleSaveAndSyncFolder()}
            >
              {syncBusy ? '同步中…' : '保存并同步目录'}
            </button>
          </div>

          <div className="backlog-google-row">
            <div>
              <strong>Google 账号云端直连</strong>
              <p className="view-note">
                如已在「偏好设置」连接 Google 账号并绑定 Focus Records 专用日历，也可直接通过 Google 云端同步待计划池（无需安装 Google Drive 客户端）。
              </p>
            </div>
            {googleAccounts.length > 0 ? (
              <div className="form-actions" style={{ marginTop: 0 }}>
                {googleAccounts.map(acc => (
                  <button
                    key={acc.account_id}
                    type="button"
                    className="secondary"
                    disabled={syncBusy}
                    onClick={() => void handleSyncGoogle(acc.account_id)}
                  >
                    同步 Google（{acc.email}）
                  </button>
                ))}
              </div>
            ) : (
              <span className="view-note">尚未连接 Google 账号（可在「偏好设置」中连接）</span>
            )}
          </div>
        </div>
      )}

      {/* Backlog Items List */}
      <div className="tasks-section" aria-busy={loading}>
        <div className="pool-tabs">
          {([['open', '待计划'], ['promoted', '已转入'], ['archived', '已掌握']] as const).map(([status, name]) =>
            <button className="plain" key={status} aria-pressed={filter === status}
              onClick={() => { setFilter(status); setPromotingId(null); }}>
              {name}{status === 'open' && <small>{openCount}</small>}
            </button>)}
          <button className="plain" disabled={loading || busy} onClick={() => void loadAll()}>刷新</button>
        </div>
        {loading ? (
          <p className="empty-state">正在读取待计划池…</p>
        ) : visible.length === 0 ? (
          <p className="empty-state">
            {filter === 'open' ? '还没有待办，先在上方记一笔。' : '暂无记录。'}
          </p>
        ) : (
          <ul className="task-cards">
            {visible.map(item => {
              const isOpen = item.status === 'open';
              const isPromoting = promotingId === item.item_id;
              const isEditing = editing?.item_id === item.item_id;
              return (
                <li
                  key={item.item_id}
                  className={`task-card backlog-item-row ${!isOpen ? 'is-completed' : ''}`}
                >
                  <div className="task-card-body">
                    {isEditing ? (
                      <form onSubmit={handleSaveEdit} className="inline-task-form">
                        <label>
                          知识点标题
                          <input
                            required
                            maxLength={200}
                            value={editTitle}
                            onChange={e => setEditTitle(e.target.value)}
                          />
                        </label>
                        <label>
                          备注<span>选填</span>
                          <textarea
                            rows={2}
                            maxLength={4000}
                            value={editNote}
                            onChange={e => setEditNote(e.target.value)}
                          />
                        </label>
                        <div className="form-actions">
                          <button type="submit" disabled={busy}>
                            保存修改
                          </button>
                          <button
                            type="button"
                            className="secondary"
                            onClick={() => setEditing(null)}
                          >
                            取消
                          </button>
                        </div>
                      </form>
                    ) : (
                      <>
                        <div className="pool-row">
                          <details>
                            <summary>{item.title}</summary>
                            <p className="task-outcome">{item.note}</p>
                            <small>记录于 {formatCreatedAt(item.created_at_utc)}</small>
                          </details>
                          {isOpen && !isPromoting && <button className="plain accent" disabled={busy} onClick={() => {
                            setPromotingId(item.item_id); setPromoteMinutes('25'); setError('');
                          }}><Icon name="plus" size={16}/>加入今日</button>}
                          <More label={`管理 ${item.title}`}>
                            {item.status !== 'promoted' && <button disabled={busy} onClick={() => void handleToggleArchive(item)}>{isOpen ? '已掌握' : '放回池中'}</button>}
                            {isOpen && <button disabled={busy} onClick={() => {
                              setEditing(item); setEditTitle(item.title); setEditNote(item.note); setPromotingId(null);
                            }}>编辑</button>}
                            <button disabled={busy} onClick={() => void handleDelete(item)}>移除</button>
                          </More>
                        </div>
                        {isPromoting && (
                          <div className="promote-inline-box">
                            <label className="promote-duration-label">
                              设定今日专注目标（分钟）
                              <input
                                type="number"
                                min="1"
                                max="1440"
                                step="any"
                                value={promoteMinutes}
                                onChange={e => setPromoteMinutes(e.target.value)}
                                autoFocus
                              />
                            </label>
                            <div className="promote-inline-actions">
                              <button
                                type="button"
                                className="hero-btn-primary"
                                disabled={busy}
                                onClick={() => void handlePromote(item)}
                              >
                                确认加入今日
                              </button>
                              <button
                                type="button"
                                className="secondary"
                                disabled={busy}
                                onClick={() => setPromotingId(null)}
                              >
                                取消
                              </button>
                            </div>
                          </div>
                        )}

                      </>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </section>
  );
}
