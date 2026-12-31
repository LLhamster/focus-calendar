import { useEffect, useRef, type ReactNode } from 'react';

const paths = {
 moon:'M20.6 14.6A9 9 0 0 1 9.4 3.4a9 9 0 1 0 11.2 11.2Z',
 gear:'M9.5 3l.6-1h3.8l.8 2.3 2.1 1.2 2.5-.5 1.9 3.4-1.6 1.9v3.2l1.6 2-1.9 3.5-2.5-.6-2.2 1.2-.7 2.4h-3.8l-.7-2.4-2.2-1.2-2.5.6-1.9-3.5 1.6-2v-3.1L2.8 8.5 4.7 5l2.5.5 2.1-1.2.2-1.3Z M15.4 12a3.4 3.4 0 1 1-6.8 0 3.4 3.4 0 1 1 6.8 0',
 mini:'M4.5 4.5h15q1.5 0 1.5 1.5v12q0 1.5-1.5 1.5h-15Q3 19.5 3 18V6q0-1.5 1.5-1.5z M12 11h6v5h-6z',
 plus:'M12 4v16M4 12h16', down:'M6 9l6 6 6-6', right:'M9 6l6 6-6 6',back:'M20 12H4m7-7-7 7 7 7',
 check:'M5 12l4.5 4.5L19 7',close:'M6 6l12 12M18 6 6 18', edit:'M4 20l1-5L17 3l4 4L9 19zM14 6l4 4',
 slider:'M3 7h5m4 0h9M3 17h10m4 0h4M12 7a2 2 0 1 1-4 0 2 2 0 1 1 4 0M17 17a2 2 0 1 1-4 0 2 2 0 1 1 4 0',
 clock:'M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0M12 7v5l3 2',
 sync:'M4 10a8 8 0 0 1 14-4l2 2m0-5v5h-5m5 6a8 8 0 0 1-14 4l-2-2m0 5v-5h5',
 list:'M9 6h12M9 12h12M9 18h12M3 6h1M3 12h1M3 18h1',
 note:'M17 21H5q-2 0-2-2V5q0-2 2-2h14q2 0 2 2v10zM15 21v-6h6M8 8h8M8 12h4',
 cal:'M4 5h16v16H4zM8 3v4m8-4v4M4 10h16',
  dots:'M4 12h.1m7.9 0h.1m7.9 0h.1',
  play:'M6 4 20 12 6 20Z',
  pause:'M6 4h4v16H6ZM14 4h4v16h-4Z',
  sun:'M16 12a4 4 0 1 1-8 0 4 4 0 1 1 8 0M12 2v2m0 16v2M2 12h2m16 0h2M5 5l1.5 1.5m11 11L19 19M5 19l1.5-1.5m11-11L19 5',
  target:'M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M16 12a4 4 0 1 1-8 0 4 4 0 1 1 8 0'
};

export function Icon({ name, size = 19 }: { name: keyof typeof paths; size?: number }) {
  const solid = name === 'play' || name === 'pause';
  return <svg aria-hidden="true" width={size} height={size} viewBox="0 0 24 24" fill={solid ? 'currentColor' : 'none'}
    stroke="currentColor" strokeWidth={name === 'dots' ? 3.4 : solid ? 1 : 1.8} strokeLinecap="round" strokeLinejoin="round">
    <path d={paths[name]} />
  </svg>;
}

export function More({ label, children }: { label: string; children: ReactNode }) {
  const ref = useRef<HTMLDetailsElement>(null);
  return <details className="more" ref={ref}
    onBlur={event => { if (!event.currentTarget.contains(event.relatedTarget)) event.currentTarget.open = false; }}
    onKeyDown={event => {
      if (event.key === 'Escape') {
        event.currentTarget.open = false;
        event.currentTarget.querySelector('summary')?.focus();
      }
    }}
    onToggle={event => {
      const menu = event.currentTarget;
      if (menu.open) menu.classList.toggle('above', menu.getBoundingClientRect().bottom + (menu.lastElementChild?.clientHeight ?? 0) > window.innerHeight - 12);
    }}>
    <summary title={label} aria-label={label}><Icon name="dots" /></summary>
    <div className="menu-items" onClick={event => {
      if ((event.target as Element).closest('button') && ref.current) ref.current.open = false;
    }}>{children}</div>
  </details>;
}

export function Drawer({ title, onClose, children }: { title: string; onClose: () => void; children: ReactNode }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const dialog = ref.current!;
    dialog.showModal();
    return () => dialog.close();
  }, []);
  return <dialog className="drawer" aria-label={title} ref={ref} onCancel={onClose}
    onClick={event => { if (event.target === ref.current) onClose(); }}>
    <div className="drawer-content">
      <header className="row-between"><strong>{title}</strong>
        <button className="plain" aria-label="关闭详情" onClick={onClose}><Icon name="close" size={23} /></button>
      </header>
      {children}
    </div>
  </dialog>;
}

export function TaskNotes({ task }: { task: { description: string; expected_outcome: string } }) {
  return <div className="task-notes">
    <h3><Icon name="note" />任务描述</h3>
    <p>{task.description || '未填写任务描述'}</p>
    <h3><Icon name="target" />预期成果</h3>
    <p>{task.expected_outcome || '未填写预期成果'}</p>
  </div>;
}
