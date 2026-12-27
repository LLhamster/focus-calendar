use super::*;
use crate::analysis::{AnalysisRunRecord, ModelAdapterConfig, StructuredAnalysisResult};

impl TaskRepository {
    pub fn model_adapter_config(&self) -> Result<ModelAdapterConfig, AppError> {
        let saved: Option<String> = self
            .connection
            .query_row(
                "SELECT value FROM settings WHERE key='model_adapter_config'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        match saved {
            Some(json) => serde_json::from_str(&json)
                .map_err(|e| AppError::new("analysis_config", e.to_string())),
            None => Ok(ModelAdapterConfig::default()),
        }
    }

    pub fn save_model_adapter_config(
        &mut self,
        config: ModelAdapterConfig,
    ) -> Result<ModelAdapterConfig, AppError> {
        let config = config.validate()?;
        let json = serde_json::to_string(&config)
            .map_err(|e| AppError::new("serialization", e.to_string()))?;
        self.connection.execute(
            "INSERT INTO settings(key,value) VALUES('model_adapter_config',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [json],
        )?;
        Ok(config)
    }

    pub fn save_analysis_run(&mut self, record: &AnalysisRunRecord) -> Result<(), AppError> {
        let result_json = record
            .result
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| AppError::new("serialization", e.to_string()))?;
        self.connection.execute(
            "INSERT INTO analysis_runs(analysis_id,input_snapshot_hash,start_date,end_date,time_zone,task_id,model_id,prompt_version,metric_version,coverage_summary,status,result_json,error_message,created_at) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            params![
                record.analysis_id,
                record.input_snapshot_hash,
                record.start_date,
                record.end_date,
                record.time_zone,
                record.task_id,
                record.model_id,
                record.prompt_version,
                record.metric_version,
                record.coverage_summary,
                record.status,
                result_json,
                record.error_message,
                record.created_at,
            ],
        )?;
        Ok(())
    }

    pub fn list_analysis_runs(
        &self,
        current_snapshot_hash: Option<&str>,
    ) -> Result<Vec<AnalysisRunRecord>, AppError> {
        let mut stmt = self.connection.prepare(
            "SELECT analysis_id,input_snapshot_hash,start_date,end_date,time_zone,task_id,model_id,prompt_version,metric_version,coverage_summary,status,result_json,error_message,created_at FROM analysis_runs ORDER BY created_at DESC LIMIT 30",
        )?;
        let rows = stmt.query_map([], |r| {
            let input_snapshot_hash: String = r.get(1)?;
            let result_raw: Option<String> = r.get(11)?;
            let result = result_raw
                .as_deref()
                .and_then(|s| serde_json::from_str::<StructuredAnalysisResult>(s).ok());
            let is_stale_snapshot =
                current_snapshot_hash.is_some_and(|cur| cur != input_snapshot_hash.as_str());
            Ok(AnalysisRunRecord {
                analysis_id: r.get(0)?,
                input_snapshot_hash,
                start_date: r.get(2)?,
                end_date: r.get(3)?,
                time_zone: r.get(4)?,
                task_id: r.get(5)?,
                model_id: r.get(6)?,
                prompt_version: r.get(7)?,
                metric_version: r.get(8)?,
                coverage_summary: r.get(9)?,
                status: r.get(10)?,
                result,
                error_message: r.get(12)?,
                created_at: r.get(13)?,
                is_stale_snapshot,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }
}

#[cfg(test)]
mod tests;
