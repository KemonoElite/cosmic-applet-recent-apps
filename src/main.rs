// SPDX-License-Identifier: GPL-3.0-only

use tracing_subscriber::EnvFilter;

fn main() -> cosmic::iced::Result {
    // The panel re-logs an applet's stdout at info level, which its own warn
    // filter drops, and its stderr at error level, which it keeps. So log to
    // stderr, without colour codes (the journal shows those lines as "blob
    // data") and without timestamps (the journal adds its own).
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("warn,cosmic_applet_recent_apps=info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .without_time()
        .init();

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        "starting recent apps applet"
    );

    cosmic_applet_recent_apps::run()
}
