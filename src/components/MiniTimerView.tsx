import { Icon } from './Controls';

export function MiniTimerView({ title, time, progress, state, paused, toggle, onExpand }: {
  title: string; time: string; progress: number; state: string; paused: boolean;
  toggle?: () => void; onExpand: () => void;
}) {
  return <div className="mini-shell" data-tauri-drag-region aria-label="迷你专注模式">
    <div className="mini-row" data-tauri-drag-region>
      <span className="mini-dot" title={state} />
      <span className="mini-title" title={title} data-tauri-drag-region>{title}</span>
      <button className="plain" onClick={onExpand} aria-label="还原完整窗口" title="还原完整窗口"><Icon name="mini" /></button>
    </div>
    <div className="mini-row" data-tauri-drag-region>
      <strong data-tauri-drag-region aria-label={`剩余时间 ${time}`}>{time}</strong>
      <small data-tauri-drag-region>{state}</small>
      {toggle && <button className="primary-circle" onClick={toggle} aria-label={paused ? '开始或继续专注' : '暂停专注'}>
        <Icon name={paused ? 'play' : 'pause'} />
      </button>}
    </div>
    <progress value={progress} max="100" aria-label="本轮进度" />
  </div>;
}
