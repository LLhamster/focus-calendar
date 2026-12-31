use super::*;
use crate::export::{sha256_hex, ExportRequest, EXPORT_SCHEMA_VERSION};
use crate::reports::NoteInput;
use std::collections::BTreeMap;

fn read_zip_entries(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let bytes = std::fs::read(path).unwrap();
    let mut cursor = 0usize;
    let mut entries = BTreeMap::new();
    while cursor + 4 <= bytes.len() {
        let sig = u32::from_le_bytes(bytes[cursor..cursor + 4].try_into().unwrap());
        if sig != 0x0403_4b50 {
            break;
        }
        let size = u32::from_le_bytes(bytes[cursor + 18..cursor + 22].try_into().unwrap()) as usize;
        let name_len =
            u16::from_le_bytes(bytes[cursor + 26..cursor + 28].try_into().unwrap()) as usize;
        let extra_len =
            u16::from_le_bytes(bytes[cursor + 28..cursor + 30].try_into().unwrap()) as usize;
        let name_start = cursor + 30;
        let name = String::from_utf8(bytes[name_start..name_start + name_len].to_vec()).unwrap();
        let data_start = name_start + name_len + extra_len;
        let data = bytes[data_start..data_start + size].to_vec();
        entries.insert(name, data);
        cursor = data_start + size;
    }
    entries
}

#[test]
fn empty_range_export_uses_null_for_unknown_metrics_and_valid_hashes() {
    let dir = tempfile::tempdir().unwrap();
    let mut repo = TaskRepository::open(&dir.path().join("db")).unwrap();
    let out_dir = dir.path().join("exports");
    std::fs::create_dir_all(&out_dir).unwrap();

    let result = repo
        .export_zip(ExportRequest {
            output_dir: out_dir.to_string_lossy().into_owned(),
            start_date: "2026-12-24".into(),
            end_date: "2026-12-24".into(),
            time_zone: "Asia/Shanghai".into(),
            task_id: None,
            overwrite: false,
        })
        .unwrap();
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(result.tasks_count, 0);
    assert_eq!(result.sessions_count, 0);
    assert_eq!(result.events_count, 0);

    let entries = read_zip_entries(Path::new(&result.file_path));
    assert_eq!(entries.len(), 6);
    let manifest_bytes = entries
        .iter()
        .find(|(k, _)| k.ends_with("/manifest.json"))
        .unwrap()
        .1;
    let manifest: serde_json::Value = serde_json::from_slice(manifest_bytes).unwrap();
    assert_eq!(manifest["export_schema_version"], EXPORT_SCHEMA_VERSION);
    for file in manifest["files"].as_array().unwrap() {
        let p = file["path"].as_str().unwrap();
        let data = &entries[p];
        assert_eq!(file["size_bytes"].as_u64().unwrap(), data.len() as u64);
        assert_eq!(file["sha256"].as_str().unwrap(), sha256_hex(data));
    }

    let summary_bytes = entries
        .iter()
        .find(|(k, _)| k.ends_with("/summary.json"))
        .unwrap()
        .1;
    let summary: serde_json::Value = serde_json::from_slice(summary_bytes).unwrap();
    assert!(summary["task_completion_rate"].is_null());
    assert!(summary["target_duration_ratio"].is_null());
    assert!(summary["determined_pause_ms"].is_null());
}

#[test]
fn export_handles_cross_midnight_context_only_notes_newlines_recovery_and_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let mut repo = TaskRepository::open(&dir.path().join("db")).unwrap();
    let (day_start, _) = day_range("2026-12-24", "UTC").unwrap();

    let task = repo
        .create(TaskInput {
            title: "中文任务 | 第一行".into(),
            target_ms: 120_000,
            description: "当前描述".into(),
            expected_outcome: "期望产出\n第二行".into(),
            time_zone: "UTC".into(),
            planned_start_utc: Some("2026-12-23T23:58:00Z".into()),
            planned_end_utc: Some("2026-12-24T00:10:00Z".into()),
            all_day_start_date: None,
            all_day_end_date: None,
        })
        .unwrap();

    // Seed a cross-midnight finished session with a normal segment and a recovery-corrected segment.
    let sid = "sess-cross";
    repo.connection
        .execute(
            "INSERT INTO settings(key,value) VALUES('session_description:sess-cross',?1)",
            ["专注开始时的描述"],
        )
        .unwrap();
    repo.connection
        .execute(
            "INSERT INTO focus_sessions(session_id,task_id,device_id,state,title_snapshot,expected_outcome_snapshot,target_ms_snapshot,focus_target_ms,time_zone_snapshot,started_at,ended_at,end_reason,last_checkpoint_at,confirmed_active_ms) VALUES(?1,?2,'dev1','finished',?3,?4,120000,120000,'UTC',?5,?6,'completed',?6,120000)",
            params![sid, task.task_id, task.title, task.expected_outcome, day_start - 60_000, day_start + 60_000],
        )
        .unwrap();
    repo.connection
        .execute(
            "INSERT INTO focus_segments(segment_id,session_id,ordinal,started_at_utc,ended_at_utc,active_ms,valid,recovery_reason) VALUES('seg-1',?1,0,?2,?3,115000,1,NULL),('seg-2',?1,1,?3,?4,5000,1,'user_confirmed')",
            params![sid, day_start - 60_000, day_start + 55_000, day_start + 60_000],
        )
        .unwrap();
    // Seed a cancelled session on the same day.
    repo.connection
        .execute(
            "INSERT INTO focus_sessions(session_id,task_id,device_id,state,title_snapshot,expected_outcome_snapshot,target_ms_snapshot,focus_target_ms,time_zone_snapshot,started_at,ended_at,end_reason,last_checkpoint_at,confirmed_active_ms) VALUES('sess-cancel',?1,'dev1','cancelled',?2,'',120000,120000,'UTC',?3,?4,'cancelled',?4,30000)",
            params![task.task_id, task.title, day_start + 100_000, day_start + 130_000],
        )
        .unwrap();
    repo.connection
        .execute(
            "INSERT INTO focus_segments(segment_id,session_id,ordinal,started_at_utc,ended_at_utc,active_ms,valid) VALUES('seg-c','sess-cancel',0,?1,?2,30000,0)",
            params![day_start + 100_000, day_start + 130_000],
        )
        .unwrap();

    // Seed events: one before midnight (context_only), pause+resume in range, and duration_corrected in range.
    let before_midnight = "2026-12-23T23:59:00Z";
    let in_range_pause = "2026-12-24T00:00:10Z";
    let in_range_resume = "2026-12-24T00:00:25Z";
    let in_range_corr = "2026-12-24T00:01:00Z";
    for (idx, (etype, ts)) in [
        ("session_started", before_midnight),
        ("focus_paused", in_range_pause),
        ("focus_resumed", in_range_resume),
        ("duration_corrected", in_range_corr),
    ]
    .into_iter()
    .enumerate()
    {
        repo.connection
            .execute(
                "INSERT INTO execution_events(event_id,operation_id,event_index,event_type,task_id,session_id,device_id,occurred_at,recorded_at,display_time_zone,origin,actor,payload) VALUES(?1,?2,?3,?4,?5,?6,'dev1',?7,?7,'UTC','local','user','{}')",
                params![Uuid::new_v4().to_string(), format!("op-{idx}"), 0, etype, task.task_id, sid, ts],
            )
            .unwrap();
    }

    // Add versioned notes with Chinese text and newlines: v1 superseded by v2.
    let n1 = repo
        .save_note(
            &Uuid::new_v4().to_string(),
            NoteInput {
                task_id: task.task_id.clone(),
                session_id: Some(sid.into()),
                category: "outcome".into(),
                content: "旧版产出".into(),
                rating: Some(3),
                supersedes_id: None,
            },
        )
        .unwrap();
    repo.save_note(
        &Uuid::new_v4().to_string(),
        NoteInput {
            task_id: task.task_id.clone(),
            session_id: Some(sid.into()),
            category: "outcome".into(),
            content: "新版产出\n包含换行与|竖线".into(),
            rating: Some(5),
            supersedes_id: Some(n1.note_id),
        },
    )
    .unwrap();

    let out_dir = dir.path().join("exports");
    std::fs::create_dir_all(&out_dir).unwrap();
    let result = repo
        .export_zip(ExportRequest {
            output_dir: out_dir.to_string_lossy().into_owned(),
            start_date: "2026-12-24".into(),
            end_date: "2026-12-24".into(),
            time_zone: "UTC".into(),
            task_id: None,
            overwrite: false,
        })
        .unwrap();

    let entries = read_zip_entries(Path::new(&result.file_path));
    let get = |suffix: &str| -> &[u8] {
        entries
            .iter()
            .find(|(k, _)| k.ends_with(suffix))
            .unwrap()
            .1
            .as_slice()
    };

    // Every JSONL line must be independently valid JSON (newlines escaped).
    let sessions_text = std::str::from_utf8(get("/sessions.jsonl")).unwrap();
    let sessions: Vec<serde_json::Value> = sessions_text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(sessions.len(), 2);
    let cross = sessions.iter().find(|s| s["session_id"] == sid).unwrap();
    let current: serde_json::Value = serde_json::from_slice(get("/tasks.jsonl")).unwrap();
    assert_eq!(current["description"], "当前描述");
    assert_eq!(cross["description_snapshot"], "专注开始时的描述");
    assert_eq!(cross["active_notes"].as_array().unwrap().len(), 1);
    assert_eq!(
        cross["active_notes"][0]["content"],
        "新版产出\n包含换行与|竖线"
    );

    let events_text = std::str::from_utf8(get("/events.jsonl")).unwrap();
    let events: Vec<serde_json::Value> = events_text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let start_ev = events
        .iter()
        .find(|e| e["event_type"] == "session_started")
        .unwrap();
    assert_eq!(start_ev["context_only"], true);
    let pause_ev = events
        .iter()
        .find(|e| e["event_type"] == "focus_paused")
        .unwrap();
    assert_eq!(pause_ev["context_only"], false);

    let summary: serde_json::Value = serde_json::from_slice(get("/summary.json")).unwrap();
    assert_eq!(summary["cancelled_session_count"], 1);
    assert_eq!(summary["pause_count"], 1);
    assert_eq!(summary["determined_pause_ms"], 15_000);
    assert_eq!(summary["recovery_corrected_count"], 1);
    assert_eq!(summary["recovery_corrected_ms"], 5_000);
    assert_eq!(summary["tasks"][0]["start_delay_ms"], 60_000);

    let report_md = std::str::from_utf8(get("/report.md")).unwrap();
    assert!(report_md.contains("中文任务 \\| 第一行"));
    assert!(report_md.contains("新版产出<br>包含换行与\\|竖线"));
}

#[test]
fn export_refuses_silent_overwrite_and_leaves_no_artifacts_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    let mut repo = TaskRepository::open(&dir.path().join("db")).unwrap();
    let task = repo
        .create(TaskInput {
            title: "稳定性测试".into(),
            target_ms: 60_000,
            description: String::new(),
            expected_outcome: "".into(),
            time_zone: "UTC".into(),
            planned_start_utc: None,
            planned_end_utc: None,
            all_day_start_date: None,
            all_day_end_date: None,
        })
        .unwrap();

    // Missing directory fails cleanly and leaves database intact.
    let bad_dir = dir.path().join("missing-dir");
    assert_eq!(
        repo.export_zip(ExportRequest {
            output_dir: bad_dir.to_string_lossy().into_owned(),
            start_date: "2026-12-24".into(),
            end_date: "2026-12-24".into(),
            time_zone: "UTC".into(),
            task_id: None,
            overwrite: false,
        })
        .unwrap_err()
        .code,
        "invalid_path"
    );
    assert_eq!(repo.list().unwrap().len(), 1);
    assert_eq!(repo.list().unwrap()[0].task_id, task.task_id);

    // Same export_id refuses silent overwrite unless overwrite=true.
    let out_dir = dir.path().join("exports");
    std::fs::create_dir_all(&out_dir).unwrap();
    let fixed_id = "11111111-2222-3333-4444-555555555555";
    let first = repo
        .export_zip_with_id(
            ExportRequest {
                output_dir: out_dir.to_string_lossy().into_owned(),
                start_date: "2026-12-24".into(),
                end_date: "2026-12-24".into(),
                time_zone: "UTC".into(),
                task_id: None,
                overwrite: false,
            },
            fixed_id,
        )
        .unwrap();
    assert_eq!(
        repo.export_zip_with_id(
            ExportRequest {
                output_dir: out_dir.to_string_lossy().into_owned(),
                start_date: "2026-12-24".into(),
                end_date: "2026-12-24".into(),
                time_zone: "UTC".into(),
                task_id: None,
                overwrite: false,
            },
            fixed_id,
        )
        .unwrap_err()
        .code,
        "file_exists"
    );
    let overwritten = repo
        .export_zip_with_id(
            ExportRequest {
                output_dir: out_dir.to_string_lossy().into_owned(),
                start_date: "2026-12-24".into(),
                end_date: "2026-12-24".into(),
                time_zone: "UTC".into(),
                task_id: None,
                overwrite: true,
            },
            fixed_id,
        )
        .unwrap();
    assert_eq!(first.file_path, overwritten.file_path);

    // No leftover .tmp files in export directory.
    let leftover_tmp: Vec<_> = std::fs::read_dir(&out_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    assert!(leftover_tmp.is_empty());
}
