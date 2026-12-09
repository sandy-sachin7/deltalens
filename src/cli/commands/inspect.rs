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

pub fn execute(
    path_str: &str,
    version: Option<u64>,
    as_of: Option<&str>,
    fail_on_issues: bool,
    opts: OutputOpts,
) -> Result<CommandOutcome, DeltaLensError> {
    let as_of_ms = as_of.map(parse_as_of_ms).transpose()?;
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
    let stats = HealthAnalyzer::analyze_snapshot_at(&snapshot, as_of_ms);

    if opts.json {
        render_json(&stats)?;
    } else {
        let renderer = TableRenderer::new(opts.plain, opts.no_header);
        renderer.render_inspect(path_str, &stats)?;
    }

    let exit_code = if fail_on_issues && !stats.health_issues().is_empty() {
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
