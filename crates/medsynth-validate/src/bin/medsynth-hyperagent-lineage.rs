use std::path::PathBuf;

use clap::Parser;
use medsynth_validate::admit::lineage::validate_hyperagent_lineage;

/// Validate a recorded direct-Hyperagent archive and print its metadata-only receipt.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Quarantined output directory from hyperagent-import.
    #[arg(long)]
    batch: PathBuf,
    /// Independently recorded operator receipt from the original exchange.
    #[arg(long)]
    operator_receipt: PathBuf,
    /// Trusted teacher registry snapshot used for the recorded run.
    #[arg(long, default_value = "docs/teachers.md")]
    teachers: PathBuf,
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let lineage = validate_hyperagent_lineage(&cli.batch, &cli.operator_receipt, &cli.teachers)?;
    println!("{}", serde_json::to_string_pretty(&lineage)?);
    Ok(())
}
