//! `gsg-claude-direct`: an agent the desktop app can launch that speaks Pi's
//! RPC on stdio and is really Claude Code inside.
//!
//! The app launches every agent as `gentle-shell --mode rpc`; a `claude`
//! profile points `agent_command` here instead, so the tab shows Claude Code
//! with no change to the UI.

mod args;
mod bridge;
mod catalog;
mod desktop;
mod map;
mod models;
mod permissions;
mod resume;

use anyhow::Result;

fn main() -> Result<()> {
    let options = args::parse(std::env::args().skip(1));
    if options.version {
        // The app probes a launcher this way before showing the tab.
        println!("gsg-claude-direct {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    bridge::Bridge::run(options)
}
