use anyhow::{bail, Result};
use clap::Parser;
use csv::ReaderBuilder;
use log::warn;
use std::path::PathBuf;
mod engine;
mod models;

use models::TransactionRecord;

use crate::engine::Engine;

fn parse_csv_file_name(s: &str) -> Result<PathBuf> {
    let path = PathBuf::from(s);

    match path.extension().and_then(|ext| ext.to_str()) {
        Some("csv") => Ok(path),
        _ => bail!("invalid input argument, expected a valid .csv file"),
    }
}

#[derive(Parser, Debug)]
struct InputArgument {
    /// input transaction file name, must be in csv format
    #[arg(value_parser = parse_csv_file_name)]
    transaction_file: PathBuf,
}

fn main() -> Result<()> {
    // below logging is disabled to avoid polluting the output in case
    // RUST_LOG is set in the testing environment.
    // env_logger::init();

    let args = InputArgument::parse();
    let mut engine = Engine::new();

    // Create a builder with flexible columns
    // Flexible is set to support record without amount (e.g. dispute)
    let mut rdr = ReaderBuilder::new()
        .flexible(true)
        .trim(csv::Trim::All)
        .from_path(&args.transaction_file)?;

    for row in rdr.deserialize::<TransactionRecord>() {
        match row {
            Ok(row_value) => {
                let row_str = format!("{row_value:?}");
                if let Err(e) = engine.process(row_value) {
                    // we could define different error codes instead of using anyhow to support
                    // better error or warn levels based on the error we get.
                    // For example, bard request from external file can be an warn, and critical
                    // error (e.g. held does not have enough amount) can be error
                    warn!("failed to process transaction {row_str} with error: \"{e}\"");
                }
            }
            Err(e) => {
                // here we could also print the raw row for better logging
                // I am skipping that to make the code simple.
                // The assumption here is we ignore invalid transactions,
                // and record them for further checking
                warn!("invalid row value received {e}");
            }
        }
    }

    engine.write_output()?;

    Ok(())
}
