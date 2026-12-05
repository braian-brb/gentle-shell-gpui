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
mod follow;
mod follow_pi;
mod images; // zanagsu: a followed pane's prompt images
mod map;
mod models;
mod permissions;
mod questions;
mod resume;
mod suggest; // zanagsu: a followed pane's next-prompt guess
mod tower;
mod usage;

use anyhow::Result;

fn main() -> Result<()> {
    let options = args::parse(std::env::args().skip(1));
    if options.version {
        // The app probes a launcher this way before showing the tab.
        println!("gsg-claude-direct {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    // A follow tab speaks for a pane that already runs Claude Code: nothing is
    // launched, the pane's transcript is read.
    match options.follow_pane {
        Some(_) if options.follow_format.as_deref() == Some("pi") => follow_pi::run(options),
        Some(_) => follow::run(options),
        None => bridge::Bridge::run(options),
    }
}
