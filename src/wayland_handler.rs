// SPDX-License-Identifier: GPL-3.0-only

//! Watches the compositor's toplevel list so the applet knows which window has
//! focus, and activates windows on request. Adapted from the minimize applet in
//! pop-os/cosmic-applets.

use std::{
    collections::HashMap,
    os::{
        fd::{FromRawFd, RawFd},
        unix::net::UnixStream,
    },
};

use cosmic::{
    cctk::{
        self,
        cosmic_protocols::{
            toplevel_info::v1::client::zcosmic_toplevel_handle_v1,
            toplevel_management::v1::client::zcosmic_toplevel_manager_v1,
        },
        sctk::{
            self,
            reexports::{calloop, calloop_wayland_source::WaylandSource},
            registry::{ProvidesRegistryState, RegistryState},
            seat::{Capability, SeatHandler, SeatState},
        },
        toplevel_info::{ToplevelInfoHandler, ToplevelInfoState},
        toplevel_management::{ToplevelManagerHandler, ToplevelManagerState},
        wayland_client::{
            ConnectError, Connection, DispatchError, QueueHandle, WEnum,
            globals::{GlobalError, registry_queue_init},
            protocol::wl_seat::WlSeat,
        },
        wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1,
    },
    iced::futures::{SinkExt, channel::mpsc, executor::block_on},
};

use crate::wayland_subscription::{WaylandRequest, WaylandUpdate};

/// Set by cosmic-panel to hand its applets a socket with access to privileged
/// protocols such as toplevel management.
const PRIVILEGED_SOCKET_ENV: &str = "X_PRIVILEGED_WAYLAND_SOCKET";

#[derive(Debug, thiserror::Error)]
pub enum WaylandError {
    #[error("failed to connect to the compositor: {0}")]
    Connect(#[from] ConnectError),
    #[error("failed to initialize the registry: {0}")]
    Registry(#[from] GlobalError),
    #[error("failed to create the event loop: {0}")]
    EventLoop(#[from] calloop::Error),
    #[error("failed to register an event source: {0}")]
    InsertSource(String),
    #[error("failed to dispatch Wayland events: {0}")]
    Dispatch(#[from] DispatchError),
}

impl<T> From<calloop::InsertError<T>> for WaylandError {
    fn from(err: calloop::InsertError<T>) -> Self {
        Self::InsertSource(err.error.to_string())
    }
}

/// Runs the Wayland event loop until the applet drops its request channel.
pub fn wayland_handler(
    tx: mpsc::Sender<WaylandUpdate>,
    rx: calloop::channel::Channel<WaylandRequest>,
) -> Result<(), WaylandError> {
    let conn = match privileged_socket() {
        Some(socket) => Connection::from_socket(socket)?,
        None => Connection::connect_to_env()?,
    };
    let (globals, event_queue) = registry_queue_init(&conn)?;
    let qh = event_queue.handle();

    let mut event_loop = calloop::EventLoop::<AppData>::try_new()?;
    let loop_handle = event_loop.handle();
    WaylandSource::new(conn, event_queue).insert(loop_handle.clone())?;
    loop_handle.insert_source(rx, |event, (), state| match event {
        calloop::channel::Event::Msg(WaylandRequest::Activate(handle)) => state.activate(&handle),
        calloop::channel::Event::Closed => state.exit = true,
    })?;

    let registry_state = RegistryState::new(&globals);
    let mut app_data = AppData {
        exit: false,
        tx,
        seat_state: SeatState::new(&globals, &qh),
        toplevel_info_state: ToplevelInfoState::new(&registry_state, &qh),
        toplevel_manager_state: ToplevelManagerState::new(&registry_state, &qh),
        registry_state,
        last_sent: HashMap::new(),
    };

    while !app_data.exit {
        event_loop.dispatch(None, &mut app_data)?;
    }
    Ok(())
}

fn privileged_socket() -> Option<UnixStream> {
    let fd: RawFd = std::env::var(PRIVILEGED_SOCKET_ENV).ok()?.parse().ok()?;
    // SAFETY: cosmic-panel opens this fd for the applet process and hands over
    // its ownership through the environment; nothing else in the process uses it.
    Some(unsafe { UnixStream::from_raw_fd(fd) })
}

/// The last state forwarded to the applet for a window.
#[derive(Debug)]
struct SentState {
    app_id: String,
    activated: bool,
}

struct AppData {
    exit: bool,
    tx: mpsc::Sender<WaylandUpdate>,
    registry_state: RegistryState,
    toplevel_info_state: ToplevelInfoState,
    toplevel_manager_state: ToplevelManagerState,
    seat_state: SeatState,
    /// Windows emit an update for every title change; remembering what was
    /// last forwarded keeps those from reaching the applet.
    last_sent: HashMap<ExtForeignToplevelHandleV1, SentState>,
}

impl AppData {
    fn send(&mut self, update: WaylandUpdate) {
        if block_on(self.tx.send(update)).is_err() {
            tracing::debug!("applet stopped listening for Wayland updates");
        }
    }

    fn activate(&self, handle: &ExtForeignToplevelHandleV1) {
        let Some(seat) = self.seat_state.seats().next() else {
            tracing::warn!("no seat available, cannot activate window");
            return;
        };
        let Some(cosmic_toplevel) = self
            .toplevel_info_state
            .info(handle)
            .and_then(|info| info.cosmic_toplevel.as_ref())
        else {
            return;
        };
        self.toplevel_manager_state
            .manager
            .activate(cosmic_toplevel, &seat);
    }

    fn toplevel_changed(&mut self, toplevel: &ExtForeignToplevelHandleV1) {
        let Some(info) = self.toplevel_info_state.info(toplevel) else {
            return;
        };
        let activated = info
            .state
            .contains(&zcosmic_toplevel_handle_v1::State::Activated);

        if let Some(last) = self.last_sent.get(toplevel)
            && last.activated == activated
            && last.app_id == info.app_id
        {
            return;
        }

        let app_id = info.app_id.clone();
        self.last_sent.insert(
            toplevel.clone(),
            SentState {
                app_id: app_id.clone(),
                activated,
            },
        );
        self.send(WaylandUpdate::ToplevelChanged {
            handle: toplevel.clone(),
            app_id,
            activated,
        });
    }

    fn toplevel_removed(&mut self, toplevel: &ExtForeignToplevelHandleV1) {
        self.last_sent.remove(toplevel);
        self.send(WaylandUpdate::ToplevelRemoved(toplevel.clone()));
    }
}

impl ProvidesRegistryState for AppData {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }

    sctk::registry_handlers!();
}

impl SeatHandler for AppData {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}

    fn new_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat, _: Capability) {}

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: WlSeat,
        _: Capability,
    ) {
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
}

impl ToplevelManagerHandler for AppData {
    fn toplevel_manager_state(&mut self) -> &mut ToplevelManagerState {
        &mut self.toplevel_manager_state
    }

    fn capabilities(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: Vec<WEnum<zcosmic_toplevel_manager_v1::ZcosmicToplelevelManagementCapabilitiesV1>>,
    ) {
    }
}

impl ToplevelInfoHandler for AppData {
    fn toplevel_info_state(&mut self) -> &mut ToplevelInfoState {
        &mut self.toplevel_info_state
    }

    fn new_toplevel(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        toplevel: &ExtForeignToplevelHandleV1,
    ) {
        self.toplevel_changed(toplevel);
    }

    fn update_toplevel(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        toplevel: &ExtForeignToplevelHandleV1,
    ) {
        self.toplevel_changed(toplevel);
    }

    fn toplevel_closed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        toplevel: &ExtForeignToplevelHandleV1,
    ) {
        self.toplevel_removed(toplevel);
    }
}

sctk::delegate_seat!(AppData);
sctk::delegate_registry!(AppData);
cctk::delegate_toplevel_info!(AppData);
cctk::delegate_toplevel_manager!(AppData);
