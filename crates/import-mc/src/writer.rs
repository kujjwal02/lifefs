//! Hands batches to the sink and tallies what came back.

use crate::error::ImportError;
use crate::records::{ImportRecord, KeyedRecord, SettingsRecord};
use crate::report::ReportBuilder;
use crate::sink::ImportSink;

pub(crate) struct Writer<'a, S> {
    sink: &'a mut S,
    pub report: ReportBuilder,
}

impl<'a, S: ImportSink> Writer<'a, S> {
    pub(crate) fn new(sink: &'a mut S) -> Self {
        Self {
            sink,
            report: ReportBuilder::default(),
        }
    }

    pub(crate) async fn write(&mut self, records: Vec<ImportRecord>) -> Result<(), ImportError> {
        if records.is_empty() {
            return Ok(());
        }
        let batch = records
            .into_iter()
            .map(KeyedRecord::new)
            .collect::<Result<Vec<_>, _>>()?;
        let outcomes = self
            .sink
            .write_batch(&batch)
            .await
            .map_err(|error| ImportError::Sink(Box::new(error)))?;
        if outcomes.len() != batch.len() {
            return Err(ImportError::SinkReply {
                expected: batch.len(),
                found: outcomes.len(),
            });
        }
        for (record, outcome) in batch.iter().zip(outcomes) {
            self.report.record_write(record.kind(), outcome);
        }
        Ok(())
    }

    pub(crate) async fn write_settings(
        &mut self,
        settings: &SettingsRecord,
    ) -> Result<(), ImportError> {
        let merge = self
            .sink
            .write_settings(settings)
            .await
            .map_err(|error| ImportError::Sink(Box::new(error)))?;
        self.report.settings(merge);
        Ok(())
    }
}
