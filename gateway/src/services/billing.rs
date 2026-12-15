use crate::error::ApiError;
pub use crate::repositories::usage::{
    Scope, UsageDay, UsageReport, UsageTotals, query_report, record_usage,
};
use chrono::{DateTime, TimeDelta, Utc};
use serde::Deserialize;
const DEFAULT_WINDOW_DAYS: i64 = 30;

#[derive(Deserialize)]
pub struct UsageQuery {
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
}

pub fn window(query: &UsageQuery) -> Result<(DateTime<Utc>, DateTime<Utc>), ApiError> {
    let to = query.to.unwrap_or_else(Utc::now);
    let from = query
        .from
        .unwrap_or_else(|| to - TimeDelta::days(DEFAULT_WINDOW_DAYS));
    if from >= to {
        return Err(ApiError::BadRequest("from must be before to".to_string()));
    }
    Ok((from, to))
}
