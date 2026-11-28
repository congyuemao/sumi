//! `sumi-mcp`: run the sumi painting engine as an MCP server over stdio.

use rmcp::{ServiceExt, transport::stdio};
use sumi_mcp::SumiServer;

fn main() -> anyhow::Result<()> {
    sumi_core::crashlog::install("sumi-mcp");
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.len() == 1 && args[0] == "--attach" {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        let result = runtime.block_on(sumi_mcp::attach::stdio());
        // Tokio's stdin uses a blocking OS read. Closing the window must
        // terminate the relay even if its client has not closed stdin yet.
        runtime.shutdown_background();
        return result;
    }
    if !args.is_empty() {
        anyhow::bail!("usage: sumi-mcp [--attach]");
    }
    standalone()
}

#[tokio::main]
async fn standalone() -> anyhow::Result<()> {
    // stdout carries the MCP protocol; diagnostics go to stderr.
    eprintln!("sumi-mcp {} ready on stdio", env!("CARGO_PKG_VERSION"));
    sumi_mcp::use_app_asset_folders();
    // Painting must not depend on the journal: a history folder that cannot be
    // written only turns crash recovery off.
    let mut server =
        SumiServer::standalone(&sumi_format::history::default_root()).unwrap_or_else(|e| {
            eprintln!("sumi-mcp: crash recovery is off ({e})");
            SumiServer::new()
        });
    if let Some(file) = SumiServer::default_preset_file() {
        server = server.with_preset_file(file);
    }
    let service = match server.clone().serve(stdio()).await {
        Ok(service) => service,
        Err(e) => {
            server.close_recovery();
            return Err(e.into());
        }
    };
    let mut done = std::pin::pin!(service.waiting());
    let mut timer = tokio::time::interval(std::time::Duration::from_secs(1));
    loop {
        tokio::select! {
            reason = &mut done => {
                if let rmcp::service::QuitReason::JoinError(e) = reason? {
                    return Err(e.into());
                }
                break;
            }
            _ = timer.tick() => server.maybe_checkpoint(),
        }
    }
    server.close_recovery();
    Ok(())
}
