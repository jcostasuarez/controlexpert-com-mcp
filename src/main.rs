use controlexpert_com_mcp::{
    cli,
    config::{Config, USAGE},
    server::{RMCP_SDK_VERSION, SERVER_NAME, Server},
    versions::Profile,
};
use rmcp::{ServiceExt, transport::stdio};
use std::{process::ExitCode, time::Duration};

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

    if let Some(bench_path) = cfg.bench.clone() {
        return tokio::task::spawn_blocking(move || cli::run_bench(&cfg, &bench_path))
            .await
            .unwrap_or(ExitCode::FAILURE);
    }

    let (resolved_profile, profile_match) = match Profile::resolve(&cfg.ce_version) {
        Ok(resolved) => resolved,
        Err(e) => {
            eprintln!("Error [{}]: {}", e.code, e.message);
            return ExitCode::FAILURE;
        }
    };

    if cfg.version {
        println!(
            "{SERVER_NAME} {} ({RMCP_SDK_VERSION}; Control Expert {})",
            env!("CARGO_PKG_VERSION"),
            resolved_profile.version
        );
        return ExitCode::SUCCESS;
    }

    if cfg.doctor {
        return tokio::task::spawn_blocking(move || {
            cli::run_doctor_with_profile(&cfg, resolved_profile, profile_match)
        })
        .await
        .unwrap_or(ExitCode::FAILURE);
    }

    let server = match Server::from_config_with_profile(&cfg, resolved_profile, profile_match) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Error [{}]: {}", e.code, e.message);
            return ExitCode::FAILURE;
        }
    };
    let runtime = server.session.runtime.clone();
    eprintln!(
        "{SERVER_NAME} {}: Control Expert {} ({}), profile={}, read_only={}, com_runtime={}, stdio transport, {RMCP_SDK_VERSION}",
        env!("CARGO_PKG_VERSION"),
        server.session.catalog.profile.version,
        profile_match.as_str(),
        cfg.profile.as_str(),
        server.session.path_policy.is_read_only(),
        runtime.is_some(),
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

    let Some(runtime) = runtime else {
        return match serving {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{SERVER_NAME}: MCP transport error: {e}");
                ExitCode::FAILURE
            }
        };
    };

    let hard_deadline = runtime
        .shutdown_timeout()
        .saturating_add(Duration::from_secs(2));
    let shutdown = tokio::time::timeout(hard_deadline, runtime.shutdown()).await;
    if let Err(e) = serving {
        eprintln!("{SERVER_NAME}: MCP transport error: {e}");
        if !matches!(shutdown, Ok(Ok(()))) {
            // Avoid hanging in process/runtime teardown when COM is wedged.
            std::process::exit(1);
        }
        return ExitCode::FAILURE;
    }
    match shutdown {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(e)) => {
            eprintln!("{SERVER_NAME}: shutdown error: {e}");
            // A wedged COM STA thread will not exit on its own; force clean process exit.
            std::process::exit(1);
        }
        Err(_) => {
            eprintln!(
                "{SERVER_NAME}: shutdown exceeded hard deadline ({} ms); exiting",
                hard_deadline.as_millis()
            );
            std::process::exit(1);
        }
    }
}
