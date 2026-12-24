//! `sumi-mcp`: run the sumi painting engine as an MCP server over stdio.

use rmcp::{ServiceExt, transport::stdio};
use sumi_mcp::SumiServer;

fn main() -> anyhow::Result<()> {
    sumi_core::crashlog::install("sumi-mcp");
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let attach_env = std::env::var_os(ATTACH_ENV);
    if wants_attach(&args, attach_env.as_deref()) {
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

/// Environment variable that selects attach mode without the `--attach`
/// argument: `true` or `1` attaches, anything else runs standalone. The MCP
/// bundle (`.mcpb`) sets it from its "paint in the open window" option,
/// because a bundle's arguments cannot depend on that option.
const ATTACH_ENV: &str = "SUMI_MCP_ATTACH";

fn wants_attach(args: &[std::ffi::OsString], env: Option<&std::ffi::OsStr>) -> bool {
    match args {
        [arg] => arg == "--attach",
        [] => env
            .and_then(|v| v.to_str())
            .is_some_and(|v| v.trim() == "1" || v.trim().eq_ignore_ascii_case("true")),
        _ => false,
    }
}

/// One thread does all the talking, so requests are taken up in the order
/// they arrive (see `SumiServer::call_tool`; a multi-threaded runtime makes no
/// such promise). The tools run on threads of their own.
fn standalone() -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(serve());
    // `serve` has waited for the running call. What can be left is tokio's
    // blocking read of stdin, which ends only when the client closes it.
    runtime.shutdown_background();
    result
}

async fn serve() -> anyhow::Result<()> {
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
    let (stdin, stdout) = stdio();
    let stdin = sumi_mcp::intake::Intake::new(stdin);
    let ended = stdin.ended();
    let transport = (stdin, stdout);
    let service = match server.clone().serve(transport).await {
        Ok(service) => service,
        Err(e) => {
            server.close_recovery();
            return Err(e.into());
        }
    };
    let mut done = std::pin::pin!(service.waiting());
    let mut timer = tokio::time::interval(std::time::Duration::from_secs(1));
    let mut farewell = None;
    loop {
        // rmcp gives running calls 5 s after the client has closed stdin and
        // then closes stdout. If the client left replies unread, that write
        // never ends and would keep this program alive with nobody to talk to.
        if ended.load(std::sync::atomic::Ordering::Relaxed) {
            let since = farewell.get_or_insert_with(std::time::Instant::now);
            if since.elapsed() > std::time::Duration::from_secs(8) {
                break;
            }
        }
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

#[cfg(test)]
mod tests {
    use super::wants_attach;
    use std::ffi::{OsStr, OsString};

    #[test]
    fn attach_from_argument_or_environment() {
        let attach = [OsString::from("--attach")];
        assert!(wants_attach(&attach, None));
        assert!(wants_attach(&attach, Some(OsStr::new("false"))));
        for on in ["true", "TRUE", "1", " true "] {
            assert!(wants_attach(&[], Some(OsStr::new(on))), "{on:?}");
        }
        for off in ["false", "0", "", "yes"] {
            assert!(!wants_attach(&[], Some(OsStr::new(off))), "{off:?}");
        }
        assert!(!wants_attach(&[], None));
        // A wrong argument stays a usage error, whatever the variable says.
        assert!(!wants_attach(
            &[OsString::from("-x")],
            Some(OsStr::new("1"))
        ));
    }
}
