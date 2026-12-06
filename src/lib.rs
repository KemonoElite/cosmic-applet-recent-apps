// SPDX-License-Identifier: GPL-3.0-only

//! Panel applet showing shortcuts to the most recently used apps.
//!
//! "Used" means "had a window focused". Focus changes come from the
//! compositor's toplevel list; the ordered list of app ids is persisted with
//! cosmic-config so it survives restarts and is shared between panel instances
//! (one applet process runs per output).
//!
//! Clicking an icon focuses that app's window if it is open, and launches it
//! otherwise.

mod config;
mod localize;
mod wayland_handler;
mod wayland_subscription;

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock},
};

use cosmic::{
    Element, Task, app,
    cctk::{
        sctk::reexports::calloop,
        wayland_protocols::ext::foreign_toplevel_list::v1::client::ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1,
    },
    cosmic_config::{Config, ConfigGet, CosmicConfigEntry},
    cosmic_theme::{Theme as CosmicTheme, ThemeMode},
    desktop::{IconSourceExt, fde},
    iced::{
        self, Alignment, Length, Limits, Subscription,
        id::Id as WidgetId,
        widget::{Column, Row},
    },
    surface,
    widget::autosize::autosize,
};

use crate::{
    config::{APP_ID, MAX_SHOWN, RecentAppsConfig, TOOLKIT_CONFIG_ID, ToolkitIconTheme},
    localize::localize,
    wayland_subscription::{WaylandRequest, WaylandUpdate, wayland_subscription},
};

static AUTOSIZE_MAIN_ID: LazyLock<WidgetId> = LazyLock::new(|| WidgetId::new("autosize-main"));

/// Size of the icon variant to load; the widget scales it to the panel size.
const ICON_VARIANT_SIZE: u16 = 128;

/// Starts the applet.
///
/// # Errors
///
/// Returns an error if the iced runtime fails to start or exits abnormally.
pub fn run() -> iced::Result {
    localize();
    cosmic::applet::run::<RecentApps>(())
}

/// Icon theme from the active dark/light theme config, where newer COSMIC
/// Settings builds store it.
fn theme_config_icon_theme() -> Option<String> {
    let mode = ThemeMode::config().ok()?;
    let config = if ThemeMode::is_dark(&mode).ok()? {
        CosmicTheme::dark_config()
    } else {
        CosmicTheme::light_config()
    }
    .ok()?;
    config.get("icon_theme").ok()
}

/// Icon theme from the toolkit config, where released COSMIC Settings stores it.
fn toolkit_config_icon_theme() -> Option<String> {
    let config = Config::new(TOOLKIT_CONFIG_ID, ToolkitIconTheme::VERSION).ok()?;
    config.get("icon_theme").ok()
}

/// Points the toolkit's icon lookups at the icon theme chosen in COSMIC Settings.
fn follow_desktop_icon_theme() {
    let theme = theme_config_icon_theme()
        .map(|name| (name, "theme config"))
        .or_else(|| toolkit_config_icon_theme().map(|name| (name, "toolkit config")));

    let Some((name, source)) = theme else {
        tracing::warn!("could not read the icon theme from the COSMIC theme or toolkit config");
        return;
    };
    if cosmic::icon_theme::default() != name {
        tracing::info!(icon_theme = %name, source, "using the desktop's icon theme");
        cosmic::icon_theme::set_default(name);
    }
}

/// One icon in the panel.
struct Item {
    app_id: String,
    name: String,
    icon_source: fde::IconSource,
    entry: Arc<fde::DesktopEntry>,
}

#[derive(Default)]
struct RecentApps {
    core: cosmic::app::Core,
    locales: Arc<[String]>,
    desktop_entries: Vec<fde::DesktopEntry>,
    /// App ids that failed to resolve to a desktop entry, so that a window
    /// without one doesn't trigger a rescan on every title change.
    unresolvable: HashSet<String>,
    config: RecentAppsConfig,
    config_helper: Option<Config>,
    /// What is currently drawn: the first `MAX_SHOWN` recent apps that resolve.
    items: Vec<Item>,
    /// Open windows and their app ids.
    toplevels: Vec<(ExtForeignToplevelHandleV1, String)>,
    /// The most recently focused window of each app.
    last_focused: HashMap<String, ExtForeignToplevelHandleV1>,
    wayland_tx: Option<calloop::channel::Sender<WaylandRequest>>,
    zbus: Option<zbus::Connection>,
}

#[derive(Debug, Clone)]
enum Message {
    Wayland(WaylandUpdate),
    ConfigUpdated(RecentAppsConfig),
    IconThemeChanged,
    Open(String),
    Surface(surface::Action<Message>),
}

impl RecentApps {
    fn update_desktop_entries(&mut self) {
        self.desktop_entries = fde::Iter::new(fde::default_paths())
            .filter_map(|path| fde::DesktopEntry::from_path(path, Some(&self.locales)).ok())
            .collect();
        self.unresolvable.clear();
    }

    fn find_entry(&self, app_id: &str) -> Option<&fde::DesktopEntry> {
        fde::find_app_by_id(&self.desktop_entries, fde::unicase::Ascii::new(app_id))
    }

    /// Rebuilds the drawn items from the saved list and the cached desktop entries.
    fn rebuild_items(&mut self) {
        let mut items: Vec<Item> = Vec::with_capacity(MAX_SHOWN);

        // The applet itself is skipped: it ends up in the list when run as a
        // normal window during development.
        let recent = self.config.recent.iter().filter(|id| *id != APP_ID);
        for app_id in recent {
            if items.len() == MAX_SHOWN {
                break;
            }
            let Some(entry) = self.find_entry(app_id) else {
                continue;
            };
            // Several window app ids can resolve to the same desktop entry.
            if items.iter().any(|item| item.entry.appid == entry.appid) {
                continue;
            }

            let icon_name = entry.icon().unwrap_or(&entry.appid);
            tracing::debug!(
                app_id,
                desktop_entry = %entry.appid,
                icon = icon_name,
                icon_theme = %cosmic::icon_theme::default(),
                resolved = ?cosmic::widget::icon::from_name(icon_name)
                    .prefer_svg(true)
                    .size(ICON_VARIANT_SIZE)
                    .path(),
                "recent app icon"
            );

            items.push(Item {
                app_id: app_id.clone(),
                name: entry
                    .full_name(&self.locales)
                    .map_or_else(|| entry.appid.clone(), Cow::into_owned),
                icon_source: fde::IconSource::from_unknown(icon_name),
                entry: Arc::new(entry.clone()),
            });
        }

        self.items = items;
    }

    /// Marks `app_id` as the most recently used app.
    fn record_use(&mut self, app_id: &str) {
        if app_id == APP_ID
            || self.config.is_most_recent(app_id)
            || self.unresolvable.contains(app_id)
        {
            return;
        }

        // Only remember apps that can be shown with an icon and launched again.
        if self.find_entry(app_id).is_none() {
            // The app might have been installed since the last scan.
            self.update_desktop_entries();
            if self.find_entry(app_id).is_none() {
                tracing::warn!(app_id, "no desktop entry found for window, not tracking it");
                self.unresolvable.insert(app_id.to_owned());
                return;
            }
        }

        if self.config.touch(app_id) {
            tracing::info!(app_id, "most recently used app");
            if let Some(helper) = &self.config_helper {
                self.config.save(helper);
            }
            self.rebuild_items();
        }
    }

    /// The window to focus when the icon for `app_id` is clicked.
    fn window_for(&self, app_id: &str) -> Option<&ExtForeignToplevelHandleV1> {
        let is_open = |handle: &&ExtForeignToplevelHandleV1| {
            self.toplevels.iter().any(|(open, _)| open == *handle)
        };

        self.last_focused.get(app_id).filter(is_open).or_else(|| {
            self.toplevels
                .iter()
                .find(|(_, id)| id == app_id)
                .map(|(handle, _)| handle)
        })
    }

    fn launch(&self, entry: Arc<fde::DesktopEntry>) {
        let Some(conn) = self.zbus.clone() else {
            tracing::error!("no D-Bus session connection, cannot launch");
            return;
        };
        let launcher = cosmic_launch::EntryLauncher::new(entry, Arc::clone(&self.locales));

        tokio::spawn(async move {
            let result = cosmic_launch::spawn(
                &conn,
                &launcher,
                None,
                &[],
                None,
                Vec::new(),
                &[] as &[String],
            )
            .await;
            if let Err(why) = result {
                tracing::error!(?why, "failed to spawn application");
            }
        });
    }

    fn handle_wayland(&mut self, update: WaylandUpdate) {
        match update {
            WaylandUpdate::Init(tx) => self.wayland_tx = Some(tx),
            WaylandUpdate::Finished => {
                tracing::error!("Wayland subscription ended");
                self.wayland_tx = None;
            }
            WaylandUpdate::ToplevelChanged {
                handle,
                app_id,
                activated,
            } => self.toplevel_changed(handle, app_id, activated),
            WaylandUpdate::ToplevelRemoved(handle) => {
                self.toplevels.retain(|(open, _)| *open != handle);
                self.last_focused.retain(|_, focused| *focused != handle);
            }
        }
    }

    fn toplevel_changed(
        &mut self,
        handle: ExtForeignToplevelHandleV1,
        app_id: String,
        activated: bool,
    ) {
        match self.toplevels.iter_mut().find(|(open, _)| *open == handle) {
            Some((_, id)) => id.clone_from(&app_id),
            None => self.toplevels.push((handle.clone(), app_id.clone())),
        }

        if activated && !app_id.is_empty() {
            self.record_use(&app_id);
            self.last_focused.insert(app_id, handle);
        }
    }

    fn open(&self, app_id: &str) {
        if let Some(handle) = self.window_for(app_id) {
            let Some(tx) = &self.wayland_tx else {
                tracing::warn!(
                    app_id,
                    "Wayland connection unavailable, cannot focus window"
                );
                return;
            };
            if tx.send(WaylandRequest::Activate(handle.clone())).is_err() {
                tracing::warn!(app_id, "Wayland thread stopped, cannot focus window");
            }
        } else if let Some(item) = self.items.iter().find(|item| item.app_id == app_id) {
            self.launch(Arc::clone(&item.entry));
        }
    }

    /// Drawn while there is nothing to show yet, so the applet is never an
    /// invisible 1x1 widget (which looks exactly like "the applet didn't load").
    fn placeholder(&self) -> Element<'_, Message> {
        let applet = &self.core.applet;
        applet
            .applet_tooltip::<Message>(
                applet.icon_button("document-open-recent-symbolic"),
                fl!("empty-tooltip"),
                false,
                Message::Surface,
                None,
            )
            .into()
    }

    fn icon_button<'a>(&'a self, item: &'a Item) -> Element<'a, Message> {
        let applet = &self.core.applet;
        let (icon_size, _) = applet.suggested_size(false);
        let (major_padding, cross_padding) = applet.suggested_padding(false);
        let (h_padding, v_padding) = if applet.is_horizontal() {
            (major_padding, cross_padding)
        } else {
            (cross_padding, major_padding)
        };

        let icon = cosmic::widget::icon(item.icon_source.as_cosmic_icon())
            .size(ICON_VARIANT_SIZE)
            .width(icon_size.into())
            .height(icon_size.into());

        let button = cosmic::widget::button::custom(
            cosmic::widget::layer_container(icon).center(Length::Fill),
        )
        .width(Length::Fixed(f32::from(icon_size + 2 * h_padding)))
        .height(Length::Fixed(f32::from(icon_size + 2 * v_padding)))
        .class(cosmic::theme::Button::AppletIcon)
        .on_press_down(Message::Open(item.app_id.clone()));

        applet
            .applet_tooltip::<Message>(button, item.name.clone(), false, Message::Surface, None)
            .into()
    }
}

impl cosmic::Application for RecentApps {
    type Message = Message;
    type Executor = cosmic::SingleThreadExecutor;
    type Flags = ();
    const APP_ID: &'static str = APP_ID;

    fn init(core: cosmic::app::Core, (): ()) -> (Self, app::Task<Message>) {
        follow_desktop_icon_theme();

        let config_helper = Config::new(APP_ID, RecentAppsConfig::VERSION).ok();
        let config = config_helper
            .as_ref()
            .and_then(|helper| RecentAppsConfig::get_entry(helper).ok())
            .unwrap_or_default();

        let zbus = iced::futures::executor::block_on(zbus::Connection::session())
            .inspect_err(|why| tracing::error!(%why, "failed to connect to the D-Bus session bus"))
            .ok();

        let mut app = Self {
            core,
            locales: fde::get_languages_from_env().into(),
            config,
            config_helper,
            zbus,
            ..Default::default()
        };
        app.update_desktop_entries();
        app.rebuild_items();
        tracing::info!(
            desktop_entries = app.desktop_entries.len(),
            saved_recents = app.config.recent.len(),
            shown = app.items.len(),
            "recent apps applet started"
        );

        (app, Task::none())
    }

    fn core(&self) -> &cosmic::app::Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut cosmic::app::Core {
        &mut self.core
    }

    fn style(&self) -> Option<iced::theme::Style> {
        Some(cosmic::applet::style())
    }

    fn system_theme_update(
        &mut self,
        _keys: &[&'static str],
        _new_theme: &CosmicTheme,
    ) -> app::Task<Message> {
        follow_desktop_icon_theme();
        Task::none()
    }

    fn system_theme_mode_update(
        &mut self,
        _keys: &[&'static str],
        _new_mode: &ThemeMode,
    ) -> app::Task<Message> {
        follow_desktop_icon_theme();
        Task::none()
    }

    fn update(&mut self, message: Message) -> app::Task<Message> {
        match message {
            Message::Wayland(update) => self.handle_wayland(update),
            // Another panel's instance of this applet saved a new list.
            Message::ConfigUpdated(config) => {
                if self.config != config {
                    self.config = config;
                    self.rebuild_items();
                }
            }
            Message::IconThemeChanged => follow_desktop_icon_theme(),
            Message::Open(app_id) => self.open(&app_id),
            Message::Surface(action) => {
                return cosmic::task::message(cosmic::Action::Surface(action));
            }
        }
        Task::none()
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            wayland_subscription().map(Message::Wayland),
            self.core
                .watch_config::<ToolkitIconTheme>(TOOLKIT_CONFIG_ID)
                .map(|_| Message::IconThemeChanged),
            self.core.watch_config(APP_ID).map(|update| {
                for why in update.errors {
                    tracing::error!(%why, "failed to watch config");
                }
                Message::ConfigUpdated(update.config)
            }),
        ])
    }

    fn view(&self) -> Element<'_, Message> {
        let content: Element<_> = if self.items.is_empty() {
            self.placeholder()
        } else {
            let buttons = self.items.iter().map(|item| self.icon_button(item));
            #[expect(clippy::cast_precision_loss, reason = "panel spacing is a few pixels")]
            let spacing = self.core.applet.spacing as f32;

            if self.core.applet.is_horizontal() {
                Row::with_children(buttons)
                    .align_y(Alignment::Center)
                    .spacing(spacing)
                    .into()
            } else {
                Column::with_children(buttons)
                    .align_x(Alignment::Center)
                    .spacing(spacing)
                    .into()
            }
        };

        autosize(content, AUTOSIZE_MAIN_ID.clone())
            .limits(Limits::NONE.min_width(1.).min_height(1.))
            .into()
    }
}
