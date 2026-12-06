// SPDX-License-Identifier: GPL-3.0-only

use std::any::TypeId;

use cosmic::{
    cctk::{
        sctk::reexports::calloop,
        wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1,
    },
    iced::{
        Subscription,
        futures::{self, SinkExt, channel::mpsc},
        stream,
    },
};

use crate::wayland_handler::wayland_handler;

/// Events sent from the Wayland thread to the applet.
#[derive(Debug, Clone)]
pub enum WaylandUpdate {
    /// The Wayland thread is running and accepts requests on this channel.
    Init(calloop::channel::Sender<WaylandRequest>),
    /// The Wayland thread has stopped; requests are no longer handled.
    Finished,
    /// A window appeared, or its app id or focus state changed.
    ToplevelChanged {
        handle: ExtForeignToplevelHandleV1,
        app_id: String,
        activated: bool,
    },
    ToplevelRemoved(ExtForeignToplevelHandleV1),
}

/// Requests sent from the applet to the Wayland thread.
#[derive(Debug, Clone)]
pub enum WaylandRequest {
    Activate(ExtForeignToplevelHandleV1),
}

/// Runs the Wayland event loop on its own thread and streams its updates.
pub fn wayland_subscription() -> Subscription<WaylandUpdate> {
    Subscription::run_with(TypeId::of::<WaylandUpdate>(), |_| {
        stream::channel(1, |mut output: mpsc::Sender<WaylandUpdate>| async move {
            let (request_tx, request_rx) = calloop::channel::channel();
            let runtime = tokio::runtime::Handle::current();

            std::thread::spawn(move || {
                runtime.block_on(async move {
                    _ = output.send(WaylandUpdate::Init(request_tx)).await;
                    if let Err(why) = wayland_handler(output.clone(), request_rx) {
                        tracing::error!(%why, "Wayland handler failed");
                    }
                    _ = output.send(WaylandUpdate::Finished).await;
                });
            });

            futures::future::pending::<()>().await;
        })
    })
}
