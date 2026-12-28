# SpinDeck

A TV-style (10-foot living-room) **optical disc and local media player** for Linux written in Rust. Built with **GTK4**, **libmpv 2.6** (OpenGL rendering + native `discnav`), **libcdio**, and custom animated **Cairo** disc artwork.

## Features

- **Optical Discs & Disc Images**:
  - **DVD-Video** (`/dev/sr*`, `.iso`, `VIDEO_TS` folders) with **full interactive disc menus** (`dvd://menu`).
  - **Blu-ray** (`/dev/sr*`, `.iso`, `BDMV` folders) with **HDMV interactive menus** (`bd://menu`) and color remote keys. *(BD-J Java-based Blu-ray menus require a Java JRE such as `jre-openjdk`.)*
  - **DVD-Audio** (`dvda://` / `AUDIO_TS` folders).
  - **Audio CD** (`cdda://`) with automatic track listing, exact durations, and CD-TEXT album/track titles via `libcdio`.
  - Live optical drive scanning & safe eject (`E`).
- **Interactive Disc Menu Navigation**:
  - Boots directly into disc menus when **Boot DVDs & Blu-rays into Disc Menu** is enabled (default ON).
  - Detects active menus live via mpv's `disc-menu-active` property and displays a **DISC MENU ACTIVE** badge.
  - While a menu is active, **Arrow keys** and **Enter / Space** automatically navigate the disc's own menu buttons, and **Esc / BackSpace** sends `prev`.
  - Direct **mouse hover and click** on the video canvas forwards exact letterbox-mapped normalized coordinates to `discnav mouse-move` / `discnav mouse-click`.
  - Slide-out **Disc Menu Remote Drawer** (`M`): D-Pad + OK, Root Menu, Title Menu, Popup / Chapter Menu, Audio Menu, Subtitles Menu, Angle Menu, Go Up, Return, and Blu-ray Red / Green / Yellow / Blue keys.
- **Local Audio & Video Folders**:
  - Auto-discovers `~/Videos` and `~/Music` on first launch; add/remove folders anytime.
  - Detects `VIDEO_TS`, `BDMV`, and `AUDIO_TS` folders as single unified disc cards.
  - Scans `.iso`, `.img`, video (`.mp4`, `.mkv`, `.avi`, `.mov`, `.webm`, `.m2ts`, etc.), and audio (`.flac`, `.mp3`, `.ogg`, `.opus`, `.wav`, `.m4a`, etc.).
- **10-Foot TV Interface**:
  - Obsidian cinema aesthetic with glowing focus halos designed for viewing across a room.
  - Animated spinning optical disc hero art and Audio CD / Music now-playing stage.
  - Slide-out **Chapters, Audio Tracks & Subtitles** drawer (`T`).
  - Persistent settings in `~/.config/spindeck/config.json` (disc menu boot toggle, DVD/Blu-ray regions, hardware decoding, fullscreen on play, library folders, recent history).

## Keyboard / Remote Controls

| Key | Action |
|---|---|
| `Arrows` | Navigate UI — or navigate **on-disc menu buttons** when `DISC MENU ACTIVE` |
| `Enter` / `Space` | Select / OK — or pause/play video & audio |
| `M` | Toggle **Disc Menu Remote** drawer (`Shift+M` jumps straight to Root Menu) |
| `T` | Toggle **Chapters, Audio & Subtitles** drawer |
| `A` / `S` | Cycle audio track / subtitle track |
| `←` / `→` | Seek −10s / +10s (when not inside a disc menu) |
| `N` / `P` (or `PgDn` / `PgUp`) | Next / Previous chapter or audio track |
| `+` / `-` (or `↑` / `↓` during video) | Volume up / down |
| `O` | Pin/toggle video OSD overlay |
| `F` / `F11` | Toggle fullscreen |
| `E` | Eject optical disc |
| `/` | Focus search in Library |
| `Esc` | Close drawer, exit menu (`prev`), or go back |
| `Ctrl+Q` | Quit |

## Steam Controller & Gamepad Support (No Steam Required)

SpinDeck reads Linux `evdev` (`/dev/input/event*`) directly in a background thread with hotplug detection, so Steam Controllers (wired, wireless dongle, or Bluetooth via the kernel's `hid-steam` driver) and standard gamepads work without Steam open.

| Button | TV Menus (Home / Library / Audio) | Video Playback | Disc Menu Active |
|---|---|---|---|
| **D-Pad / Left Stick** | Navigate focus | Seek ±10s / Volume ±5% | Navigate on-disc buttons |
| **A** | Select | Play / Pause | Activate disc menu button |
| **B** | Back | Back / Exit | Return from menu |
| **X** | Scan drive / Play-Pause (Audio) | Disc Menu Remote drawer | Disc Menu Remote drawer |
| **Y** | Fullscreen | Chapters & Tracks drawer | Root Menu |
| **Start** | Settings | Disc Menu Remote drawer | Disc Menu Remote drawer |
| **Back / Select** | Eject disc | Toggle/pin OSD | Title Menu |
| **Steam / Guide** | Home | Fullscreen | Fullscreen |
| **LB / RB** | Prev / Next track (Audio) | Prev / Next chapter | Go Up Menu / Popup Menu |
| **LT / RT** | Volume −5% / +5% | Seek −30s / +30s | Audio Menu / Sub Menu |

If your distro restricts `/dev/input/event*`, install `steam-devices` (udev rules) or add your user to the `input` group. Check **Settings → System Capabilities** to see live controller status.

## Build & Run

System libraries required (already installed on this system): `gtk4`, `mpv` (0.42+ / client API 2.6+ for native `discnav`), `libcdio`, `libepoxy`.

```bash
cd spindeck
cargo test --offline
cargo build --release --offline
./target/release/spindeck
```

You can also open a disc image, folder, or media file directly:

```bash
./target/release/spindeck /path/to/movie.iso
./target/release/spindeck /path/to/MyDVD/VIDEO_TS
```
