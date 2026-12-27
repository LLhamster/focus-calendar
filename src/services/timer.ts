import { invoke } from '@tauri-apps/api/core';
import type { Task } from './tasks';

export interface TimerSnapshot {
  state: 'idle' | 'focusing' | 'paused' | 'recovery_required' | 'finished' | 'cancelled' | 'resting';
  revision: number;
  session: null | { id: string; task: Task; target_ms: number; active_ms: number; end_reason: string | null };
  rest_remaining_ms: number;
  completed_cycles: number;
  short_break_ms: number;
  long_break_ms: number;
  recovery: null | { reason: string; from_utc: number; to_utc: number; original_active_ms: number; max_credit_ms: number; credited_ms: number; resolved: boolean };
  exit_requested: boolean;
}

export type TimerAction = { kind: 'start'; task_id: string; focus_ms: number; short_break_ms: number; long_break_ms: number }
  | { kind: 'resolve_recovery'; add_ms: number; continue_focus: boolean }
  | { kind: 'exit'; finish: boolean }
  | { kind: 'pause'; reason_code?: string; reason_text?: string }
  | { kind: 'resume' | 'finish' | 'cancel' | 'start_break' | 'skip_break' | 'dismiss' | 'cancel_exit' };

export const timerService = {
  snapshot: () => invoke<TimerSnapshot>('timer_snapshot'),
  command: (operationId: string, revision: number, action: TimerAction) =>
    invoke<TimerSnapshot>('timer_command', { operationId, revision, action }),
};
