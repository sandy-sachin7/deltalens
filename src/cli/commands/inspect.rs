use crate::cli::output_opts::{CommandOutcome, OutputOpts};
use crate::core::analyzer::health::HealthAnalyzer;
use crate::core::reader::DeltaLogReader;
use crate::core::storage::storage_for;
use crate::error::DeltaLensError;
use crate::render::json::render_json;
use crate::render::table::TableRenderer;

pub fn parse_as_of_ms(raw: &str) -> Result<i64, DeltaLensError> {
    let trimmed = raw.trim();
    if let Ok(ms) = trimmed.parse::<i64>() {
        return Ok(ms);
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(trimmed) {
        return Ok(dt.timestamp_millis());
    }
    if let Ok(nd) = chrono::NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        let dt = nd
            .and_hms_milli_opt(23, 59, 59, 999)
            .ok_or_else(|| DeltaLensError::InvalidInput(trimmed.to_string()))?;
        return Ok(dt.and_utc().timestamp_millis());
    }
    Err(DeltaLensError::InvalidInput(format!(
        "Invalid --as-of value '{trimmed}': expected YYYY-MM-DD, RFC3339 timestamp, or epoch milliseconds"
    )))
}

use crate::core::config::DeltalensConfig;
use crate::core::model::stats::HealthThresholds;

#[derive(Debug, Clone, Default)]
pub struct InspectOverrides {
    pub small_file_mb: Option<u64>,
    pub max_small_file_pct: Option<f64>,
    pub max_skew: Option<f64>,
}

pub fn execute(
    path_str: &str,
    version: Option<u64>,
    as_of: Option<&str>,
    overrides: InspectOverrides,
    fail_on_issues: bool,
    opts: OutputOpts,
) -> Result<CommandOutcome, DeltaLensError> {
    let as_of_ms = as_of.map(parse_as_of_ms).transpose()?;
    let mut thresholds: HealthThresholds = DeltalensConfig::load().thresholds;
    if let Some(mb) = overrides.small_file_mb {
        thresholds.small_file_threshold_mb = mb;
    }
    if let Some(pct) = overrides.max_small_file_pct {
        thresholds.max_small_file_pct = pct;
    }
    if let Some(skew) = overrides.max_skew {
        thresholds.max_skew_score = skew;
    }
    let small_file_bytes = thresholds
        .small_file_threshold_mb
        .saturating_mul(1024 * 1024)
        .min(i64::MAX as u64) as i64;

    let (storage, root) = storage_for(path_str)?;
    let reader = DeltaLogReader::new(storage, &root)?;
    let snapshot = reader.read_snapshot_log(version)?;

    if opts.verbose {
        eprintln!(
            "[verbose] inspect target=v{} checkpoint={:?} files_read={} commits_replayed={} warnings={}",
            snapshot.target_version,
            snapshot.checkpoint_version,
            snapshot.files_read,
            snapshot.commits.len(),
            snapshot.warnings.len()
        );
        for w in &snapshot.warnings {
            eprintln!("[warning] {}:{}: {}", w.path, w.line, w.message);
        }
    }

    let num_actions: usize = snapshot.checkpoint_actions.len()
        + snapshot
            .commits
            .iter()
            .map(|c| c.actions.len())
            .sum::<usize>();
    let stats =
        HealthAnalyzer::analyze_snapshot_with_options(&snapshot, as_of_ms, small_file_bytes);

    if opts.json {
        render_json(&stats)?;
    } else {
        let renderer = TableRenderer::new(opts.plain, opts.no_header);
        renderer.render_inspect_with_thresholds(path_str, &stats, &thresholds)?;
    }

    let exit_code =
        if fail_on_issues && !stats.health_issues_with_thresholds(&thresholds).is_empty() {
            2
        } else {
            0
        };

    Ok(CommandOutcome {
        num_commits: snapshot.files_read,
        num_actions,
        table_version: stats.current_version,
        exit_code,
    })
}
