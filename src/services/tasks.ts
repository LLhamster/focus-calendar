import { invoke } from '@tauri-apps/api/core';

export interface TaskInput {
  title: string;
  target_ms: number;
  description: string;
  expected_outcome: string;
  time_zone: string;
  planned_start_utc: string | null;
  planned_end_utc: string | null;
  all_day_start_date: string | null;
  all_day_end_date: string | null;
}

export interface Task extends TaskInput {
  task_id: string;
  status: 'open' | 'completed';
  local_revision: number;
  deleted_at: number | null;
  source_kind?: 'local' | 'google_calendar';
  account_id?: string | null;
  managed?: boolean;
}

export const taskService = {
  list: () => invoke<Task[]>('list_tasks'),
  create: (input: TaskInput) => invoke<Task>('create_task', { input }),
  update: (task: Task, input: TaskInput) =>
    invoke<Task>(task.source_kind === 'google_calendar' ? 'update_google_task' : 'update_task', { id: task.task_id, revision: task.local_revision, input }),
  setCompleted: (task: Task) => invoke<Task>('set_task_completed', { id: task.task_id, revision: task.local_revision, completed: task.status !== 'completed' }),
  delete: (task: Task) =>
    invoke<void>(task.source_kind === 'google_calendar' ? 'delete_google_task' : 'delete_task', { id: task.task_id, revision: task.local_revision }),
};

export function errorMessage(error: unknown): string {
  if (typeof error === 'object' && error !== null && 'message' in error && typeof error.message === 'string') return error.message;
  return typeof error === 'string' ? error : '操作失败，请刷新后重试。若持续失败，请重启应用并保留数据库文件。';
}
