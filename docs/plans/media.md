# Rot Media (`apps/rot-media`)

Video and music player on libmpv. Parity: Celluloid / Haruna (video),
Elisa (music library). Uses: `Ui::set_fullscreen`/`inhibit_idle`, `Layout::overlay()`,
`SplitPane`, `SidebarStack`, `VideoSurface`, `FileDialog`, drop target,
`IconGrid` + `TableModel::thumbnail`, `Slider::marks`; `rot-codec` (covers),
`rot_core::watch`, `rot_desktop::{thumbs, abus}`.

## Features

- Open files, folders (recursive, natural sort), URLs (mpv's ytdl hook;
  `yt-dlp` optional), `.m3u/.m3u8/.pls`; CLI `rot-media [FILE|URL]...`;
  drop files on the window; recent files (File › Recent).
- Transport: play/pause, stop, previous/next, seek bar with chapter ticks
  and elapsed/remaining time (click toggles), ±5 s / ±60 s seek, frame
  step forward/back, speed 0.25–4× (`[`, `]`, Backspace resets), A-B
  loop, repeat (off/one/all), shuffle, volume + mute (wheel over video).
- Tracks: Audio › Track, Subtitles › Track (rebuilt from mpv `track-list`),
  load external subtitle, subtitle visibility/delay/scale, audio delay.
- Chapters menu; Video › Aspect (auto, 16:9, 4:3, 2.35:1), Deinterlace,
  Rotate, Equalizer dialog (brightness, contrast, saturation, gamma,
  hue: `Slider`s bound to mpv properties), Hardware decoding toggle.
- Screenshot (with/without subtitles) to `player.screenshot_dir`.
- Fullscreen (F11, double click): sidebar and bars hidden, controls drawn
  over the video (overlay layout) and auto-hidden after
  `player.autohide_ms` without pointer motion; idle inhibited while a
  video plays (not for audio, not while paused).
- Resume position (mpv `save-position-on-quit`, `watch-later-dir` =
  `~/.local/state/rot/media/watch_later`).
- Queue page: the playlist as a `Table` (title, artist, duration), Enter
  plays, Delete removes, Alt+Up/Down moves, Save as `.m3u8`.
- Music library (Elisa): pages Albums (`IconGrid` with cover thumbnails),
  Artists, Tracks, Genres (`Table`s, sortable, Ctrl+F filter); play or
  enqueue album/artist/selection; now-playing strip with cover; gapless
  audio and ReplayGain (mpv `gapless-audio`, `replaygain`).
- MPRIS 2 (`org.mpris.MediaPlayer2.rot_media`): Player + metadata + art
  URL, so media keys and any MPRIS client control it.

Allowed gaps: `media-seek-preview` (thumbnail on seek-bar hover),
`media-dvd` (disc menus), `media-cast`.

## Crate layout

```
src/main.rs      argv (files/URLs, --help), run()
src/config.rs    SCHEMA (data/media.schema.toml), semantics()
src/app.rs       Media: build, command(), event(), message()
src/player.rs    Player: libmpv2 handle; property observers → PlayerEvent on a thread
                 (wait_event loop) → Waker; typed commands (load, seek, set_prop, cycle)
src/video.rs     EGL on the VideoSurface: khronos-egl display/context, wayland-egl window,
                 libmpv2 render context (OpenGL, get_proc_address = eglGetProcAddress,
                 MPV_RENDER_PARAM_WL_DISPLAY for VA-API interop); render on one dedicated
                 render thread that owns the EGL context (mpv's update callback wakes it;
                 the UI thread never waits for GL)
src/queue.rs     Queue model (TableModel), shuffle order, m3u read/write
src/library.rs   scan (walkdir) + lofty tags → Track index on a worker; covers (embedded,
                 then cover.jpg/folder.jpg) through rot_codec::thumbnail; index cache library.json; `rot_core::watch` for changes
src/mpris.rs     MPRIS server on rot_desktop::abus (one worker thread, executor-less connection,
                 backoff); commands → Waker
src/menus.rs     menu bar construction and dynamic track/chapter menus (MenuBar::menu_mut)
```

## Widgets

Root column: `MenuBar` · `SplitPane`(`SidebarStack` nav [Now playing,
Queue, Albums, Artists, Tracks, Genres] | page) · transport row (`Toolbar`
items prev/play/next, `Label` time, `Slider` seek with `marks`, `Slider`
volume, `Toolbar` toggles repeat/shuffle) · `StatusBar`. Now-playing page:
`Container` with `Layout::overlay()` holding `VideoSurface` (grow) and, in
fullscreen, the transport row anchored bottom; for audio a cover
`Icon::image` + title `Label`s instead of the surface. Context menu on
the video: `Ui::open_menu_at`. Dialogs: `FileDialog`, Open URL
(`DialogSpec::text_field`), Equalizer (custom body of `Slider`s).

## Configuration (`data/media.schema.toml`)

The keys and defaults below go into the schema file. Give each key its type,
its range or choices (as the comments say), a label, help text and a group.
Each `[keys]` line becomes a `[[command]]` with that default chord. Several
chords are written `A|B`, and `""` unbinds a standard command.

```toml
schema = 1
[player]
volume = 100            # 0..=150, start volume
hwdec = "auto-safe"     # passed to mpv; "no" disables
resume = true
seek_step = 5           # seconds; seek_step_large = 60
seek_step_large = 60
autohide_ms = 2000
screenshot_dir = ""     # "" = $XDG_PICTURES_DIR/Screenshots
mpv_config = false      # also read ~/.config/mpv/mpv.conf
[player.mpv]            # any mpv option = string, applied before init; mpv's error is reported
[library]
folders = []            # [] = $XDG_MUSIC_DIR
[keys]                  # player keys are Scope::Focused (never steal typing in search)
# play_pause="Space" seek_forward="Right" seek_back="Left" seek_forward_large="Up"
# seek_back_large="Down" next="Ctrl+Right" previous="Ctrl+Left" fullscreen="F11"
# mute="m" volume_up="Ctrl+Up" volume_down="Ctrl+Down" frame_step="." frame_back=","
# speed_up="]" speed_down="[" speed_reset="Backspace" subtitle_next="j" audio_next="Shift+j"
# screenshot="s" open="Ctrl+O" open_url="Ctrl+U" "page.now"="Ctrl+1" … "page.genres"="Ctrl+6"
```

## Data, state, errors

- `Player` owns all mpv state; the UI holds only the last observed
  properties (`pause`, `time-pos`, `duration`, `volume`, `track-list`,
  `chapter-list`, `playlist`, `media-title`, `metadata`). The mpv
  playlist is the queue (one source of truth); `queue.rs` mirrors it.
- Seek bar: `Changed` while dragging seeks `absolute+keyframes`;
  release seeks `absolute+exact`. Time-pos updates are coalesced
  (`send_latest`).
- Library index: `~/.local/state/rot/media/library.json` (path, mtime,
  tags); rescans only changed files; covers cached as PNG thumbnails via
  `rot_desktop::thumbs` keyed by file URI.
- Errors: mpv `end-file` with error → status bar "Could not play
  <name>: <mpv reason>" and the queue moves on; EGL/GL failure → status
  bar names the failing call and audio keeps playing; MPRIS name taken →
  one status line, playback unaffected.

## Dependencies

Crates: `libmpv2` (feature `render`), `khronos-egl` (feature `static`),
`wayland-egl`, `lofty`, `rot-codec` (`photo`), `walkdir`, `serde_json`; D-Bus
through `rot_desktop::abus`. Arch `depends`: `mpv` (libmpv), `libglvnd`,
`mesa`, `wayland`, `fontconfig`, `libxkbcommon`, `inter-font`, `rot-data`,
`dbus`; `optdepends`: `yt-dlp: streaming sites`, `orca`. `makedepends`: none new
(`wayland` is already a makedepends/depends of every rot-ui package since
rot-ui links libwayland-client; `libglvnd` provides libEGL for
`khronos-egl`/`wayland-egl`, `mesa` the drivers). rot-ui's `VideoSurface`
(see ARCHITECTURE, "VideoSurface and fonts") hands `video.rs` a
`NativeSurface`; `libmpv2` 7.0.1 (Nov 2026) and `libmpv2-sys` are maintained,
so no hand-written FFI is needed. Render on a dedicated thread; destroy the
EGL surface before removing the widget.

## Packaging and catalog

`package_rot-media()` per README; desktop file `Exec=rot-media %U`,
`Categories=AudioVideo;Audio;Video;Player;`, `MimeType=` video/* and
audio/* types mpv plays (copy the list of mpv's own `mpv.desktop`).
Default handler for `video/*` and `audio/*` in `rot-mimeapps.list`.
Catalog: append `"rot-media"` to `rot-apps`.

## Build order and commits

1. Skeleton, config, `Player` with audio only (no video surface): open,
   queue page, transport, tracks menus, MPRIS. Commit "rot-media: player
   core, queue, MPRIS".
2. `video.rs` on `VideoSurface`: EGL + render API, resize, hwdec,
   fullscreen with overlay controls and idle inhibit, screenshots,
   equalizer. Commit "rot-media: video output".
3. Library: scan, index, pages, covers, watch. Commit "rot-media: music library".
4. Packaging, desktop file, mimeapps, catalog, ARCHITECTURE rows. Commit
   "rot-media: package".
