import { useCallback, useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { isTauri } from '@tauri-apps/api/core';
import { version } from '../package.json';
import './style.css';
import './workspace.css';
import { TaskWorkspace } from './components/TaskWorkspace';
import { BacklogView } from './components/BacklogView';
import { HistoryView } from './components/HistoryView';
import { AnalysisView } from './components/AnalysisView';
import { SettingsView } from './components/SettingsView';
import { Icon, More } from './components/Controls';
import { desktopService, dateInZone, type DayReport, type DesktopSettings, type ThemeMode, type UpdateCheckResult } from './services/reports';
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

function App() {
  const [tab, setTab] = useState<NavTab>('today');
  const [selected, setSelected] = useState('');
  const [miniMode, setMiniMode] = useState(false);
  const [settings, setSettings] = useState<DesktopSettings | null>(null);
  const [todayReport, setTodayReport] = useState<DayReport | null>(null);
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
    if (isTauri()) {
      try {
        await desktopService.setMiniMode(enabled);
        setMiniMode(enabled);
      } catch (failure) {
        setError(errorMessage(failure));
      }
    }
  }, []);

  const handleExitSnapshot = useCallback(
    (snapshot: TimerSnapshot | null) => {
      if (snapshot?.state === 'recovery_required' && !snapshot.exit_requested && miniMode) void toggleMiniMode(false);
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
          if (tab !== 'history') setTodayReport(value);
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

  const themeLabel = effectiveTheme === 'dark' ? '切换到浅色模式' : '切换到深色模式';
  const themeButton = <button className="plain" title={themeLabel} aria-label={themeLabel} onClick={toggleTheme}>
    <Icon name={effectiveTheme === 'dark' ? 'sun' : 'moon'} size={21} />
  </button>;

  return (
    <div className={miniMode ? 'app-shell mini-mode' : 'app-shell'}>
      <header className="app-header">
        <div className="brand">
          <svg width="30" height="30" viewBox="0 0 30 30" aria-hidden="true" fill="currentColor">
            <path d="M0 18a15 15 0 0 1 30 0Z"/><path d="M1 22H29M7 27H23" stroke="currentColor" strokeWidth="2.5" strokeLinecap="round"/>
          </svg>
          <span>Focus Calendar</span>
        </div>
        <nav aria-label="主导航">
          {([['today','今日专注'],['backlog','待计划池'],['history','执行历史'],['analysis','执行分析']] as const).map(([id, label]) =>
            <button key={id} className="plain" aria-current={tab === id ? 'page' : undefined} onClick={() => setTab(id)}>
              {label}{id === 'backlog' && backlogCount > 0 && <small>{backlogCount}</small>}
            </button>)}
        </nav>
        <div className="utilities">
          {themeButton}
          <button className="plain" aria-label="偏好设置" title="偏好设置" aria-current={tab === 'settings' ? 'page' : undefined} onClick={() => setTab('settings')}>
            <Icon name="gear" size={22} />
            {updateInfo?.has_update && <span className="update-dot" title={`发现新版本 v${updateInfo.latest_version}`} />}
          </button>
          <More label="应用菜单">
            <button onClick={() => void toggleMiniMode(true)}>迷你悬浮窗</button>
            <button onClick={() => void quit()}>退出应用</button>
            <small>Focus Calendar · v{version}</small>
          </More>
        </div>
      </header>
      <main className={tab === 'today' ? 'app-main' : 'app-main other-view'}>
        {error && (
          <div role="alert" className="error">
            <span>{error}</span>
            <button className="secondary" onClick={() => { void loadSettings(); changed(); }}>
              重新读取
            </button>
          </div>
        )}

        <TaskWorkspace
          compact={tab !== 'today'}
          selected={selected}
          onSelect={setSelected}
          mini={miniMode}
          themeButton={themeButton}
          onExpand={() => void toggleMiniMode(false)}
          onGoToday={() => setTab('today')}
          report={todayReport}
          settings={settings}
          refreshKey={refresh}
          onChanged={changed}
          onEnterMini={() => void toggleMiniMode(true)}
          onExitRequested={handleExitSnapshot}
        />
        {tab === 'backlog' && (
          <BacklogView
            timeZone={settings?.time_zone ?? 'Asia/Shanghai'}
            onPromoted={task => { setSelected(task.task_id); changed(); }}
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
                  className="secondary"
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
