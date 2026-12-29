import { useEffect, useState, type FormEvent } from 'react';
import { SelectField } from './SelectField';
import { isTauri } from '@tauri-apps/api/core';
import {
  desktopService, duration, localTime,
  type AnalysisPreview, type AnalysisRunRecord, type ModelAdapterConfig,
} from '../services/reports';
import { errorMessage, taskService, type Task } from '../services/tasks';

const defaultConfig: ModelAdapterConfig = {
  enabled: false,
  endpoint_url: 'http://127.0.0.1:11434/v1/chat/completions',
  model_id: 'qwen2.5:7b',
  include_titles: true,
  include_notes: false,
  include_timeline: true,
};

export function AnalysisView({ timeZone, defaultDate }: { timeZone: string; defaultDate: string }) {
  const [config, setConfig] = useState<ModelAdapterConfig>(defaultConfig);
  const [apiKey, setApiKey] = useState('');
  const [hasKey, setHasKey] = useState(false);
  const [tasks, setTasks] = useState<Task[]>([]);
  const [startDate, setStartDate] = useState(defaultDate);
  const [endDate, setEndDate] = useState(defaultDate);
  const [taskId, setTaskId] = useState('');
  const [preview, setPreview] = useState<AnalysisPreview | null>(null);
  const [runs, setRuns] = useState<AnalysisRunRecord[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');

  useEffect(() => {
    if (!isTauri()) return;
    void desktopService.modelAdapterConfig().then(setConfig).catch(() => {});
    void desktopService.hasModelApiKey().then(setHasKey).catch(() => {});
    void taskService.list().then(setTasks).catch(() => {});
    void desktopService.listAnalysisRuns().then(setRuns).catch(() => {});
  }, []);

  async function saveConfig(event: FormEvent) {
    event.preventDefault();
    setBusy(true); setError(''); setNotice('');
    try {
      const saved = await desktopService.saveModelAdapterConfig(config);
      setConfig(saved);
      if (apiKey.trim()) {
        await desktopService.saveModelApiKey(apiKey);
        setApiKey('');
        setHasKey(true);
      }
      setNotice('模型适配器配置已保存；API 密钥独立存放在系统凭据库，不写入 SQLite 或导出文件。');
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setBusy(false); }
  }

  async function clearApiKey() {
    setBusy(true); setError(''); setNotice('');
    try {
      await desktopService.saveModelApiKey('');
      setHasKey(false);
      setNotice('已清除系统凭据库中的模型 API 密钥。');
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setBusy(false); }
  }

  async function buildPreview() {
    setBusy(true); setError(''); setNotice('');
    try {
      const result = await desktopService.previewAnalysis({
        start_date: startDate, end_date: endDate, time_zone: timeZone, task_id: taskId || null,
      });
      setPreview(result);
      setRuns(await desktopService.listAnalysisRuns(result.input_snapshot_hash));
      setNotice('已生成发送预览。请检查隐私字段与程序确定性统计，确认后再决定是否发送。');
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setBusy(false); }
  }

  async function confirmAndRun() {
    if (!preview) return;
    setBusy(true); setError(''); setNotice('');
    try {
      const run = await desktopService.runAnalysis({
        start_date: startDate, end_date: endDate, time_zone: timeZone,
        task_id: taskId || null, user_confirmed_send: true,
      });
      setRuns(await desktopService.listAnalysisRuns(preview.input_snapshot_hash));
      if (run.status === 'completed') {
        setNotice('分析完成，所有证据 ID 均已通过本机快照白名单校验。');
      } else {
        setError(run.error_message ?? '模型分析未通过校验或请求失败。');
      }
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setBusy(false); }
  }

  return <section className="history-view" aria-labelledby="analysis-title">
    <h1 id="analysis-title">执行分析（0.4）</h1>
    <p>程序统计由本机 Rust 确定性计算，模型仅作为可选只读复盘助手；模型关闭或不可用时不影响本地记录与导出。</p>
    {error && <p role="alert" className="error">{error}</p>}
    {notice && <p role="status" className="notice">{notice}</p>}

    <details className="reflection-box">
      <summary>模型适配器与隐私配置（当前：{config.enabled ? `已启用 · ${config.model_id}` : '已关闭'}）</summary>
      <form onSubmit={e => void saveConfig(e)}>
        <fieldset disabled={busy}>
          <label className="checkbox-label"><input type="checkbox" checked={config.enabled} onChange={e => setConfig({ ...config, enabled: e.target.checked })} />启用应用内模型分析（默认关闭，不后台上传日志）</label>
          <label>OpenAI 兼容端点 URL<input value={config.endpoint_url} onChange={e => setConfig({ ...config, endpoint_url: e.target.value })} required /></label>
          <label>模型标识（model_id）<input value={config.model_id} onChange={e => setConfig({ ...config, model_id: e.target.value })} required /></label>
          <label>API Key<span>{hasKey ? '系统凭据库已保存（留空保持不变）' : '本地 Ollama 可留空'}</span><input type="password" value={apiKey} onChange={e => setApiKey(e.target.value)} placeholder="不会写入 SQLite 或导出包" /></label>
          <label className="checkbox-label"><input type="checkbox" checked={config.include_titles} onChange={e => setConfig({ ...config, include_titles: e.target.checked })} />发送任务标题</label>
          <label className="checkbox-label"><input type="checkbox" checked={config.include_notes} onChange={e => setConfig({ ...config, include_notes: e.target.checked })} />发送用户复盘笔记</label>
          <label className="checkbox-label"><input type="checkbox" checked={config.include_timeline} onChange={e => setConfig({ ...config, include_timeline: e.target.checked })} />发送执行时间线事件</label>
          <div className="form-actions">
            <button type="submit">保存模型配置</button>
            {hasKey && <button type="button" className="text-button" onClick={() => void clearApiKey()}>清除 API Key</button>}
          </div>
        </fieldset>
      </form>
    </details>

    <div className="reflection-box">
      <h3>选择分析范围并预览</h3>
      <div className="pause-reason-row">
        <label>开始日期<input type="date" value={startDate} onChange={e => setStartDate(e.target.value)} /></label>
        <label>结束日期<input type="date" value={endDate} onChange={e => setEndDate(e.target.value)} /></label>
      </div>
      <label>任务范围<SelectField
        value={taskId}
        onChange={setTaskId}
        options={[
          { value: '', label: '全部任务' },
          ...tasks.map(t => ({ value: t.task_id, label: t.title })),
        ]}
      /></label>
      <div className="form-actions">
        <button type="button" className="secondary" disabled={busy} onClick={() => void buildPreview()}>生成发送预览</button>
        {preview && <button type="button" disabled={busy || !config.enabled} onClick={() => void confirmAndRun()}>确认发送并运行模型分析</button>}
      </div>
      {preview && <div className="note-form">
        <p><strong>程序确定性统计（权威，模型不可覆盖）：</strong>任务 {preview.deterministic_summary.selected_task_count}（手动完成 {preview.deterministic_summary.completed_task_count}）· 有效专注 {duration(preview.deterministic_summary.total_effective_focus_ms)} · 完整周期 {preview.deterministic_summary.completed_cycles} · 提前结束 {preview.deterministic_summary.early_end_count} · 取消 {preview.deterministic_summary.cancelled_session_count} · 暂停 {preview.deterministic_summary.pause_count}</p>
        <p className="view-note">数据覆盖：{preview.coverage_summary} · 快照哈希：{preview.input_snapshot_hash.slice(0, 12)}</p>
        {preview.sample_size_warning && <p className="view-note">{preview.sample_size_warning}</p>}
        {preview.truncation_notice && <p className="error">{preview.truncation_notice}</p>}
        <details><summary>查看即将发送的原始 JSON 预览</summary><pre>{JSON.stringify(preview.send_payload_preview, null, 2)}</pre></details>
      </div>}
    </div>

    <h2>分析历史快照（{runs.length}）</h2>
    {runs.length === 0 ? <p className="empty-state">暂无历史分析记录。</p> : <ul className="history-list">{runs.map(run => <li key={run.analysis_id}>
      <div className="task-summary">
        <h3>{run.start_date} 至 {run.end_date} · {run.model_id}</h3>
        <span>{run.status === 'completed' ? '已完成' : run.status === 'rejected' ? '已拒绝（校验未过）' : '失败'}{run.is_stale_snapshot ? ' · 历史快照' : ''}</span>
      </div>
      <p className="view-note">{localTime(run.created_at, timeZone)} · 覆盖：{run.coverage_summary} · 统计口径 {run.metric_version}</p>
      {run.error_message && <p className="error">{run.error_message}</p>}
      {run.result && <div>
        <p><strong>事实摘要：</strong>{run.result.fact_summary}</p>
        <p><strong>观察模式（模型推断）：</strong>{run.result.observed_patterns.join('；') || '无'}</p>
        <p><strong>可能解释（模型推断）：</strong>{run.result.possible_explanations.join('；') || '无'}</p>
        <p><strong>改进建议（仅供参考，不自动改写任务）：</strong>{run.result.suggestions.join('；') || '无'}</p>
        <p className="view-note">适用范围：{run.result.applicable_scope} · 已验证据引用 {run.result.evidence_refs.length} 条{run.result.insufficient_evidence.length > 0 ? ` · 证据不足：${run.result.insufficient_evidence.join('；')}` : ''}</p>
      </div>}
    </li>)}</ul>}
  </section>;
}
