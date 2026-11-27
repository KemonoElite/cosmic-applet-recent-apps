# Recent Apps

A panel and dock applet for the [COSMIC](https://github.com/pop-os/cosmic-epoch) desktop that keeps shortcuts to your three most recently used apps.

## Features

- **Recent app shortcuts** - shows icons for the last 3 apps whose windows had focus, newest first
- **Focus or launch** - click an icon to bring that app's most recently focused window to the front, or launch the app if it has no open windows
- **Persistent history** - the list is saved with cosmic-config, so it survives restarts and logouts
- **Shared between panels** - every panel and dock running the applet shows the same list and updates when it changes
- **Follows your icon theme** - uses the theme chosen in COSMIC Settings and switches with it, including on light/dark mode changes
- **Panel-aware layout** - lays icons out in a row on horizontal panels and a column on vertical ones, using the panel's icon size and spacing
- **Tooltips** - hover an icon to see the app's name
- **Smart filtering** - only apps with a `.desktop` entry are tracked, an app with several window ids appears once, and uninstalled apps drop off without leaving a gap

## How it works

The applet watches the compositor's window list. Whenever a window gains focus, its app moves to the front of the history. Up to 12 apps are remembered, so if one is uninstalled the next one moves up and the applet still shows three. Until you have focused a window, it shows a single placeholder icon with the tooltip "Recently used apps will appear here".

## Requirements

- COSMIC desktop (the applet uses COSMIC's Wayland toplevel protocols, so it won't run on other desktops)
- To build from source: Rust 1.95 or newer (pinned in `rust-toolchain.toml`), [just](https://github.com/casey/just), `pkg-config`, and the development packages for `libxkbcommon`, `wayland`, `libinput`, `udev`, and `glib`

**Debian/Ubuntu/Pop!_OS:**
```sh
sudo apt install just pkg-config libxkbcommon-dev libwayland-dev libinput-dev libudev-dev libglib2.0-dev
```

**Fedora:**
```sh
sudo dnf install just pkgconf-pkg-config libxkbcommon-devel wayland-devel libinput-devel systemd-devel glib2-devel
```

**Arch:**
```sh
sudo pacman -S just pkgconf libxkbcommon wayland libinput systemd-libs glib2
```

## Installation

### NixOS (flake)

Add the flake as an input to your system flake and enable the module:

```nix
# flake.nix
inputs.recent-apps.url = "github:KemonoElite/cosmic-applet-recent-apps";
inputs.recent-apps.inputs.nixpkgs.follows = "nixpkgs";

# in your nixosSystem modules
inputs.recent-apps.nixosModules.default
{ programs.cosmic-applet-recent-apps.enable = true; }
```

Rebuild, log out and back in, then [add the applet to your panel or dock](#adding-it-to-the-panel-or-dock).

The module also has a `programs.cosmic-applet-recent-apps.package` option if you want to supply your own build.

### Home Manager

Use the overlay to get `pkgs.cosmic-applet-recent-apps` built against your own nixpkgs:

```nix
nixpkgs.overlays = [ inputs.recent-apps.overlays.default ];
home.packages = [ pkgs.cosmic-applet-recent-apps ];
```

### Nix profile

```sh
nix profile install github:KemonoElite/cosmic-applet-recent-apps
```

`nix build` on its own only creates `./result`, which COSMIC can't see. Install the applet with one of the methods above.

### From source

```sh
just build
just prefix=$HOME/.local install
```

- Uninstall: `just prefix=$HOME/.local uninstall`
- For a system-wide install, leave out `prefix` (it defaults to `/usr`) and run `sudo just install` and `sudo just uninstall`.

`just install` writes the binary, the `.desktop` entry, and the icon. The desktop entry's `Exec=` line uses the absolute path to the binary because the panel launches applets with its own `PATH`, which usually doesn't include `~/.local/bin`. For COSMIC to find a `~/.local` install, `~/.local/share` must be on your `XDG_DATA_DIRS`.

## Adding it to the panel or dock

1. Open **COSMIC Settings > Desktop > Dock > Configuration > Configure dock applets**. For the top bar, open **Desktop > Panel > Configure panel applets** instead.
2. Click **Add applet** (bottom right), search for "Recent Apps", and click **Add**.
3. Drag it into the Start, Center, or End segment.

- If the Dock page shows only **"Panel configuration is missing"** with a *Reset to default* button, the dock has never saved a configuration. Click the button, then continue as above.
- If the Dock page has a **Dock** switch, make sure it is on.

## Configuration

The applet has no settings page. Its history lives in:

```sh
~/.config/cosmic/com.system76.CosmicAppletRecentApps/v1/recent
```

The file is a list of window app ids, most recent first. To clear the history, write an empty list to it. Every running instance picks up the change right away:

```sh
echo '[]' > ~/.config/cosmic/com.system76.CosmicAppletRecentApps/v1/recent
```

The number of icons shown (`MAX_SHOWN`, default 3) and the history length (`HISTORY_LEN`, default 12) are set as constants in `src/config.rs`.

### Icons

Icons come from the theme chosen in **COSMIC Settings > Desktop > Appearance > Icon theme**. Different COSMIC versions store that setting in different places. Released builds keep it in the toolkit config (`~/.config/cosmic/com.system76.CosmicTk/v1/icon_theme`), and newer development builds keep it in the dark/light theme config. The applet checks the theme config first, then the toolkit config, at startup and again whenever either one changes.

If an app still shows a generic icon, your theme has no icon with that name and the lookup falls back to the app's own `hicolor` icon.

## Troubleshooting

### It doesn't appear in the Add applet list

COSMIC Settings finds applets by scanning the `.desktop` files on `XDG_DATA_DIRS`. Check that the applet's entry is on that path:

```sh
find -L $(echo $XDG_DATA_DIRS | tr : ' ') -name 'com.system76.CosmicAppletRecentApps.desktop' 2>/dev/null
```

If this prints nothing, the applet isn't installed anywhere COSMIC looks. See [Installation](#installation). If it prints a path, close and reopen COSMIC Settings, because the list is only scanned when the page opens. If the applet is still missing, log out and back in.

### It only shows the placeholder icon

The placeholder stays until you focus a window of an app that has a `.desktop` entry. If it never goes away, the apps you're using probably have no matching desktop entry. Check the logs for `no desktop entry found`.

### A newly launched app doesn't take focus

Launching doesn't request an activation token yet, so an app started from the applet may open behind your current window.

### Logs

The panel keeps only `warn` and higher, and it re-logs an applet's stderr at error level, so the applet writes its logs to stderr. They end up in the user journal, tagged with the applet's id:

```sh
journalctl --user -b -a | grep CosmicAppletRecentApps
```

Look for `recent apps applet started`, `most recently used app`, `no desktop entry found`, or `exited with code`. That last one means a crash, with the error message just above it. The `-a` flag shows lines the journal treats as binary.

For more detail, run the applet in a terminal with debug logging. For every app it shows, it then also prints the desktop entry, the `Icon=` name, the active theme, and the icon file it resolved:

```sh
RUST_LOG=cosmic_applet_recent_apps=debug cosmic-applet-recent-apps
```

After a rebuild, the panel keeps running the old binary until you log out and back in.

## Development

```sh
just check          # cargo check
just build debug=1  # debug build
nix develop         # shell with cargo, clippy, rustfmt, rust-analyzer and just
```

`cargoHash` in `package.nix` matches the committed `Cargo.lock`. If you change `Cargo.lock`, or a nixpkgs update changes how dependencies are vendored, `nix build` fails with a hash mismatch. Paste the printed `got: sha256-...` value into `cargoHash` and build again. In a git checkout, run `git add -A` before building, because flakes ignore untracked files.

The app id `com.system76.CosmicAppletRecentApps` follows the upstream cosmic-applets naming convention. To use your own namespace, rename it in `src/config.rs`, `justfile`, `package.nix`, and the files under `data/`.

## Packaging

Stage the install with `rootdir` and set the runtime path with `prefix`:

```sh
just vendor=1 build   # --frozen --offline, if dependencies are vendored
just rootdir="$pkgdir" prefix=/usr install
```

Keep the two separate. The desktop file's `Exec=` line is built from `prefix`, so passing a staging path there (for example `prefix="$pkgdir/usr"`) bakes the build directory into it.

## Localization

Interface text lives in Fluent files under `i18n/`. To add a language, copy `i18n/en/cosmic_applet_recent_apps.ftl` into a new locale directory (for example `i18n/de/`), translate the text to the right of each `=` while leaving the keys unchanged, and open a pull request. App names come from each app's own desktop entry and follow your system language.

## Contributing

Contributions are welcome. Please open issues and pull requests.

## License

[GPL-3.0-only](LICENSE)

## Acknowledgments

- [pop-os/cosmic-applets](https://github.com/pop-os/cosmic-applets) - the structure, Wayland handling, and build setup are modeled on the upstream applets
- [System76](https://system76.com/) / [libcosmic](https://github.com/pop-os/libcosmic) - the COSMIC desktop and UI toolkit
