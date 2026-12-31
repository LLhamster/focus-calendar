import type { ReactNode } from 'react';

export function Horizon() {
  return <svg className="horizon" viewBox="0 0 1100 140" preserveAspectRatio="none" aria-hidden="true">
    {Array.from({ length: 12 }, (_, i) => {
      const k = i / 11;
      return <path key={i} fill="none" stroke="currentColor"
        d={`M0 ${25+70*k} C205 ${25+130*k} 240 ${150-35*k} 485 ${90-16*k} S810 ${3+108*k} 1100 ${60-52*k}`} />;
    })}
  </svg>;
}

export function FocusDial({ time, progress, children }: { time: string; progress: number; children: ReactNode }) {
  return <div className="focus-dial">
    <svg viewBox="-166 -166 332 332" aria-hidden="true" strokeLinecap="round" fill="none">
      <circle r="156" stroke="var(--dial-track)" strokeWidth="2.3" />
      {Array.from({ length: 100 }, (_, i) => {
        const major = i % 4 === 0;
        return <path key={i} transform={`rotate(${3.6 * i})`} d={major ? 'M0 -143V-130' : 'M0 -143V-137'}
          stroke={i < progress ? 'currentColor' : major ? 'var(--dial-major)' : 'var(--dial-minor)'} strokeWidth={major ? 2.3 : 1.35} />;
      })}
      {progress > 0 && <circle r="156" transform="rotate(-90)" pathLength="100" stroke="currentColor" strokeWidth="4.2" strokeDasharray={`${progress} 100`} />}
      <circle cy="-156" r="7.2" transform={`rotate(${3.6 * progress})`} fill="currentColor" stroke="var(--bg-canvas)" strokeWidth="2.5" />
    </svg>
    <strong className={time.length > 5 ? 'long-time' : ''} aria-label={`剩余时间 ${time}`}>{time}</strong>
    <div className="dial-caption">{children}</div>
  </div>;
}
