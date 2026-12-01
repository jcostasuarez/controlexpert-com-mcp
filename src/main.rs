use controlexpert_com_mcp::{
    cli,
    config::{Config, USAGE},
    server::{SERVER_NAME, Server},
    versions::Profile,
};
use rmcp::{ServiceExt, transport::stdio};
use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();

    if raw_args.first().map(String::as_str) == Some("check") {
        let rest = raw_args[1..].to_vec();
        return tokio::task::spawn_blocking(move || cli::run_check_cli(&rest))
            .await
            .unwrap_or_else(|_| ExitCode::from(2));
    }

    let cfg = match Config::parse(raw_args) {
        Ok(Some(c)) => c,
        Ok(None) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    let (resolved_profile, profile_match) = match Profile::resolve(&cfg.ce_version) {
        Ok(resolved) => resolved,
        Err(e) => {
            eprintln!("Error [{}]: {}", e.code, e.message);
            return ExitCode::FAILURE;
        }
    };

    if cfg.version {
        println!(
            "{SERVER_NAME} {} (RMCP 3.12.0; Control Expert {})",
            env!("CARGO_PKG_VERSION"),
            resolved_profile.version
        );
        return ExitCode::SUCCESS;
    }

    if cfg.doctor {
        return tokio::task::spawn_blocking(move || cli::run_doctor(&cfg))
            .await
            .unwrap_or(ExitCode::FAILURE);
    }

    if let Some(bench_path) = cfg.bench.clone() {
        return tokio::task::spawn_blocking(move || cli::run_bench(&cfg, &bench_path))
            .await
            .unwrap_or(ExitCode::FAILURE);
    }

    let server = match Server::from_config(&cfg) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Error [{}]: {}", e.code, e.message);
            return ExitCode::FAILURE;
        }
    };
    let runtime = server.runtime.clone();
    eprintln!(
        "{SERVER_NAME} {}: Control Expert {} ({}), profile={}, stdio transport, RMCP 3.12.0",
        env!("CARGO_PKG_VERSION"),
        server.catalog.profile.version,
        profile_match.as_str(),
        cfg.profile.as_str()
    );

    let serving: Result<(), Box<dyn std::error::Error>> = async {
        let service = server.serve(stdio()).await?;
        tokio::select! {
            r = service.waiting() => {
                r?;
            }
            _ = tokio::signal::ctrl_c() => {
                eprintln!("{SERVER_NAME}: received Ctrl+C, shutting down gracefully");
            }
        }
        Ok(())
    }
    .await;

    let shutdown = runtime.shutdown().await;
    if let Err(e) = serving {
        eprintln!("{SERVER_NAME}: MCP transport error: {e}");
        return ExitCode::FAILURE;
    }
    if let Err(e) = shutdown {
        eprintln!("{SERVER_NAME}: shutdown error: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
