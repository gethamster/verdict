//! Read-only seam over raw OTel tables in ClickHouse (`otel_traces`,
//! `otel_logs`, written by the OTel Collector clickhouse exporter v0.164.1).
//! Stub only in M1: no ClickHouse client dependency yet (M2).

use crate::StoreError;
use async_trait::async_trait;

/// One span row, deduplicated on `supabuild.idempotency_key` read-side.
#[derive(Debug, Clone, PartialEq)]
pub struct SpanRow {
    pub trace_id: String,
    pub span_id: String,
    pub span_name: String,
    pub attributes: std::collections::BTreeMap<String, String>,
}

/// Read-only: implementations must never write to ClickHouse.
#[async_trait]
pub trait OtelReader: Send + Sync + 'static {
    async fn spans_for_thread(&self, thread_id: &str) -> Result<Vec<SpanRow>, StoreError>;
}
