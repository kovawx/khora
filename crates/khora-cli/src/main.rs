//! Ultra-thin Khora CLI bridge (`khora-cli`).

use std::process::ExitCode;

use clap::Parser;
use khora_cli::{Cli, KhoraClient};

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let client = KhoraClient::new(cli.hub_url, cli.token);
    match client.execute(cli.command).await {
        Ok(val) => {
            if let Ok(wire) = serde_json::to_string(&val) {
                println!("{wire}");
                ExitCode::SUCCESS
            } else {
                println!("{{\"err_code\":5000}}");
                ExitCode::FAILURE
            }
        }
        Err(err) => {
            println!("{err}");
            ExitCode::FAILURE
        }
    }
}
