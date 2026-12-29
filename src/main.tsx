import { useCallback, useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { isTauri } from '@tauri-apps/api/core';
import './style.css';
import './workspace.css';
import { TaskWorkspace } from './components/TaskWorkspace';
import { BacklogView } from './components/BacklogView';
import { HistoryView } from './components/HistoryView';
import { AnalysisView } from './components/AnalysisView';
import { SettingsView } from './components/SettingsView';
import { MiniTimerView } from './components/MiniTimerView';
import { desktopService, dateInZone, duration, type DayReport, type DesktopSettings, type ThemeMode, type UpdateCheckResult } from './services/reports';
import { backlogService } from './services/backlog';
import { timerService, type TimerSnapshot } from './services/timer';
import { errorMessage } from './services/tasks';

type NavTab = 'today' | 'backlog' | 'history' | 'analysis' | 'settings';

function resolveTheme(mode: ThemeMode): 'light' | 'dark' {
  if (mode === 'dark' || mode === 'light') return mode;
  return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
}

function applyTheme(mode: ThemeMode) {
  document.documentElement.dataset.theme = resolveTheme(mode);
  try {
    localStorage.setItem('fc-theme', mode);
  } catch { /* ignore storage errors */ }
}

const initialTheme = (() => {
  try {
    const saved = localStorage.getItem('fc-theme');
    if (saved === 'light' || saved === 'dark' || saved === 'system') return saved;
  } catch { /* ignore */ }
  return 'system' as ThemeMode;
})();
applyTheme(initialTheme);

function NavIcon({ tab }: { tab: NavTab }) {
  const common = { width: 16, height: 16, viewBox: '0 0 24 24', fill: 'none', stroke: 'currentColor', strokeWidth: 1.85, strokeLinecap: 'round' as const, strokeLinejoin: 'round' as const };
  if (tab === 'today') {
    return <svg {...common}><circle cx="12" cy="12" r="9" /><polyline points="12 7 12 12 15 14" /></svg>;
  }
  if (tab === 'backlog') {
    return <svg {...common}><polyline points="22 12 16 12 14 15 10 15 8 12 2 12" /><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z" /></svg>;
  }
  if (tab === 'history') {
    return <svg {...common}><rect x="3" y="4" width="18" height="17" rx="2" /><line x1="16" y1="2" x2="16" y2="6" /><line x1="8" y1="2" x2="8" y2="6" /><line x1="3" y1="10" x2="21" y2="10" /></svg>;
  }
  if (tab === 'analysis') {
    return <svg {...common}><line x1="18" y1="20" x2="18" y2="10" /><line x1="12" y1="20" x2="12" y2="4" /><line x1="6" y1="20" x2="6" y2="14" /></svg>;
  }
  return <svg {...common}><circle cx="12" cy="12" r="3" /><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.08a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51h.08a1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.08a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" /></svg>;
}

function App() {
  const [tab, setTab] = useState<NavTab>('today');
  const [miniMode, setMiniMode] = useState(false);
  const [settings, setSettings] = useState<DesktopSettings | null>(null);
  const [report, setReport] = useState<DayReport | null>(null);
  const [date, setDate] = useState(dateInZone('Asia/Shanghai'));
  const [error, setError] = useState('');
  const [refresh, setRefresh] = useState(0);
  const [backlogCount, setBacklogCount] = useState(0);
  const [exitSnapshot, setExitSnapshot] = useState<TimerSnapshot | null>(null);
  const [exitBusy, setExitBusy] = useState(false);
  const [themeMode, setThemeMode] = useState<ThemeMode>(initialTheme);
  const [updateInfo, setUpdateInfo] = useState<UpdateCheckResult | null>(null);
  const changed = useCallback(() => setRefresh(value => value + 1), []);

  const effectiveTheme = resolveTheme(themeMode);

  useEffect(() => {
    applyTheme(themeMode);
    if (themeMode !== 'system') return;
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    const onChange = () => applyTheme('system');
    mq.addEventListener('change', onChange);
    return () => mq.removeEventListener('change', onChange);
  }, [themeMode]);

  useEffect(() => {
    if (settings?.theme && settings.theme !== themeMode) {
      setThemeMode(settings.theme);
    }
  }, [settings?.theme]);

  const toggleTheme = useCallback(async () => {
    const next: ThemeMode = resolveTheme(themeMode) === 'dark' ? 'light' : 'dark';
    setThemeMode(next);
    applyTheme(next);
    if (isTauri() && settings) {
      try {
        const saved = await desktopService.saveSettings({ ...settings, theme: next });
        setSettings(saved);
      } catch (failure) {
        setError(errorMessage(failure));
      }
    }
  }, [themeMode, settings]);

  const toggleMiniMode = useCallback(async (enabled: boolean) => {
    setMiniMode(enabled);
    if (isTauri()) {
      try {
        await desktopService.setMiniMode(enabled);
      } catch (failure) {
        setError(errorMessage(failure));
      }
    }
  }, []);

  const handleExitSnapshot = useCallback(
    (snapshot: TimerSnapshot | null) => {
      if (snapshot?.exit_requested) {
        setExitSnapshot(snapshot);
        if (miniMode) {
          void toggleMiniMode(false);
        }
      } else {
        setExitSnapshot(null);
      }
    },
    [miniMode, toggleMiniMode],
  );

  async function loadSettings() {
    if (!isTauri()) return;
    try {
      setSettings(await desktopService.settings());
      setError('');
    } catch (failure) {
      setError(errorMessage(failure));
    }
  }

  const refreshBacklogCount = useCallback(() => {
    if (!isTauri()) return;
    void backlogService
      .list(false)
      .then(items => setBacklogCount(items.length))
      .catch(() => {});
  }, []);

  useEffect(() => {
    void loadSettings();
    refreshBacklogCount();
    if (isTauri()) {
      void desktopService.checkForUpdates().then(res => {
        if (res.has_update) setUpdateInfo(res);
      }).catch(() => {});
    }
    const onFocus = () => refreshBacklogCount();
    const onVisibility = () => {
      if (document.visibilityState === 'visible') {
        refreshBacklogCount();
      }
    };
    window.addEventListener('focus', onFocus);
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      window.removeEventListener('focus', onFocus);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [refreshBacklogCount]);

  useEffect(() => {
    if (!settings || miniMode) return;
    let alive = true;
    let busy = false;
    const zone = settings.time_zone;
    setReport(null);
    async function load() {
      if (busy) return;
      busy = true;
      try {
        const value = await desktopService.report(tab === 'history' ? date : dateInZone(zone), zone);
        if (alive) {
          setReport(value);
          setError('');
        }
      } catch (failure) {
        if (alive) setError(errorMessage(failure));
      } finally {
        busy = false;
      }
    }
    void load();
    const interval = window.setInterval(() => void load(), 5000);
    return () => {
      alive = false;
      window.clearInterval(interval);
    };
  }, [settings?.time_zone, date, tab, refresh, miniMode]);

  async function quit() {
    try {
      await desktopService.quit();
      if (isTauri()) {
        const snap = await timerService.snapshot();
        if (snap.exit_requested) {
          setExitSnapshot(snap);
          if (miniMode) {
            await toggleMiniMode(false);
          }
        }
      }
    } catch (failure) {
      setError(errorMessage(failure));
    }
  }

  async function resolveExit(action: 'save_exit' | 'finish_exit' | 'cancel') {
    if (!exitSnapshot || exitBusy) return;
    setExitBusy(true);
    setError('');
    try {
      const latest = await timerService.snapshot();
      if (action === 'cancel') {
        await timerService.command(crypto.randomUUID(), latest.revision, { kind: 'cancel_exit' });
        setExitSnapshot(null);
        changed();
      } else {
        await timerService.command(crypto.randomUUID(), latest.revision, {
          kind: 'exit',
          finish: action === 'finish_exit',
        });
      }
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setExitBusy(false);
    }
  }

  const exitSessionActive =
    exitSnapshot?.state === 'focusing' ||
    exitSnapshot?.state === 'paused' ||
    exitSnapshot?.state === 'recovery_required';

  if (miniMode) {
    return (
      <MiniTimerView
        settings={settings}
        onExpand={() => void toggleMiniMode(false)}
        onExitRequested={handleExitSnapshot}
      />
    );
  }

  return (
    <div className="app-shell">
      <aside className="app-sidebar" aria-label="侧边导航">
        <div className="brand-lockup">
          <div className="brand-mark" aria-hidden="true">
            <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round">
              <circle cx="12" cy="12" r="8.5" />
              <polyline points="12 7.5 12 12 15.5 14" />
            </svg>
          </div>
          <div>
            <div className="brand-title">Focus Calendar</div>
            <div className="brand-sub">专注与日程空间</div>
          </div>
        </div>

        <nav className="app-navigation" aria-label="主导航">
          {([
            ['today', '今日专注'],
            ['backlog', '待计划池'],
            ['history', '执行历史'],
            ['analysis', '执行分析'],
            ['settings', '偏好设置'],
          ] as const).map(([key, label]) => (
            <button
              key={key}
              type="button"
              className={`nav-item ${tab === key ? 'active' : ''}`}
              aria-current={tab === key ? 'page' : undefined}
              onClick={() => setTab(key)}
            >
              <NavIcon tab={key} />
              <span>{label}</span>
              {key === 'backlog' && backlogCount > 0 && (
                <span className="nav-badge">{backlogCount}</span>
              )}
              {key === 'settings' && updateInfo?.has_update && (
                <span className="update-dot" title={`发现新版本 v${updateInfo.latest_version}`} aria-label={`发现新版本 v${updateInfo.latest_version}`} />
              )}
            </button>
          ))}
        </nav>

        <div className="sidebar-footer">
          <button
            type="button"
            className="nav-item sidebar-mini-btn"
            onClick={() => void toggleTheme()}
            title={effectiveTheme === 'dark' ? '切换到浅色模式' : '切换到黑夜模式'}
          >
            {effectiveTheme === 'dark' ? (
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                <circle cx="12" cy="12" r="4.5" />
                <line x1="12" y1="2" x2="12" y2="5" /><line x1="12" y1="19" x2="12" y2="22" />
                <line x1="4.22" y1="4.22" x2="6.34" y2="6.34" /><line x1="17.66" y1="17.66" x2="19.78" y2="19.78" />
                <line x1="2" y1="12" x2="5" y2="12" /><line x1="19" y1="12" x2="22" y2="12" />
                <line x1="4.22" y1="19.78" x2="6.34" y2="17.66" /><line x1="17.66" y1="6.34" x2="19.78" y2="4.22" />
              </svg>
            ) : (
              <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
                <path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" />
              </svg>
            )}
            <span>{effectiveTheme === 'dark' ? '浅色模式' : '黑夜模式'}</span>
          </button>
          <button
            type="button"
            className="nav-item sidebar-mini-btn"
            onClick={() => void toggleMiniMode(true)}
            title="缩小为精简悬浮窗，仅显示当前任务与剩余时间"
          >
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
              <polyline points="4 14 10 14 10 20" />
              <polyline points="20 10 14 10 14 4" />
              <line x1="14" y1="10" x2="21" y2="3" />
              <line x1="3" y1="21" x2="10" y2="14" />
            </svg>
            <span>迷你悬浮窗</span>
          </button>
          <button type="button" className="nav-item sidebar-quit-btn" onClick={() => void quit()}>
            <svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.85" strokeLinecap="round" strokeLinejoin="round">
              <path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4" />
              <polyline points="16 17 21 12 16 7" />
              <line x1="21" y1="12" x2="9" y2="12" />
            </svg>
            <span>退出应用</span>
          </button>
          <div className="sidebar-version">v0.5.3 · Local First</div>
        </div>
      </aside>

      <main className="app-main">
        {error && (
          <div role="alert" className="error">
            <span>{error}</span>
            <button className="secondary" onClick={() => { void loadSettings(); changed(); }}>
              重新读取
            </button>
          </div>
        )}

        {tab !== 'settings' && tab !== 'analysis' && tab !== 'backlog' && (
          <div className="page-header-bar" aria-live="off">
            <div className="page-header-title">
              <h1>{tab === 'today' ? '今日专注' : '执行历史'}</h1>
              <div className="page-header-meta">
                {report?.date ?? '读取中'} · {settings?.time_zone ?? '读取设置中'}
              </div>
            </div>
            <div className="metric-pills">
              <span className="metric-pill">
                今日有效 <strong>{duration(report?.total_active_ms ?? 0)}</strong>
              </span>
              <span className="metric-pill accent">
                <span className="metric-pill-dot" aria-hidden="true" />
                已完成 {report?.sessions.length ?? 0} 轮
              </span>
            </div>
          </div>
        )}

        <TaskWorkspace
          compact={tab !== 'today'}
          report={tab === 'today' ? report : null}
          settings={settings}
          refreshKey={refresh}
          onChanged={changed}
          onEnterMini={() => void toggleMiniMode(true)}
          onExitRequested={handleExitSnapshot}
        />
        {tab === 'backlog' && (
          <BacklogView
            timeZone={settings?.time_zone ?? 'Asia/Shanghai'}
            onPromoted={changed}
            onCountChange={setBacklogCount}
            onGoToday={() => setTab('today')}
          />
        )}
        {tab === 'history' && <HistoryView report={report} date={date} onDate={setDate} />}
        {tab === 'analysis' && (
          <AnalysisView timeZone={settings?.time_zone ?? 'Asia/Shanghai'} defaultDate={date} />
        )}
        {tab === 'settings' &&
          (settings ? (
            <SettingsView
              settings={settings}
              initialUpdate={updateInfo}
              onUpdateChecked={setUpdateInfo}
              onSaved={value => {
                setSettings(value);
                if (value.theme) setThemeMode(value.theme);
                changed();
              }}
            />
          ) : (
            <p className="view-note">正在读取设置…</p>
          ))}
      </main>

      {exitSnapshot?.exit_requested && (
        <div className="modal-backdrop" role="alertdialog" aria-modal="true" aria-labelledby="exit-modal-title">
          <div className="modal-card">
            <h2 id="exit-modal-title">退出前保存本次专注</h2>
            <p>
              当前还有进行中或已暂停的专注记录（已自动暂停并安全落盘）。请选择退出方式：
            </p>
            <div className="modal-actions">
              <button
                type="button"
                className="hero-btn-primary"
                disabled={exitBusy}
                onClick={() => void resolveExit('save_exit')}
              >
                {exitBusy ? '正在退出…' : '保留记录并退出'}
              </button>
              {exitSessionActive && (
                <button
                  type="button"
                  className="hero-btn-ghost"
                  disabled={exitBusy}
                  onClick={() => void resolveExit('finish_exit')}
                >
                  结束周期并退出
                </button>
              )}
              <button
                type="button"
                className="text-button"
                disabled={exitBusy}
                onClick={() => void resolveExit('cancel')}
              >
                留在应用
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

const container = document.getElementById('root');
if (!container) throw new Error('Application root element is missing');
createRoot(container).render(<App />);
