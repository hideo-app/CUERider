# CueRider

[![Build](https://github.com/hideo-app/CUERider/actions/workflows/build.yml/badge.svg)](https://github.com/hideo-app/CUERider/actions/workflows/build.yml)

Open source cue playout for radio, podcasts and live shows, inspired by QLab 5. A desktop app for **Windows** (10/11, 64-bit), built with **Vue 3 + TypeScript + Tauri 2**. The interface is in **English and Italian** (it follows the system language).

## Features

### Workspace
- **Several cue lists and carts** in tabs, each with its own playhead; GO acts on the active list
- **Tree cue list** with collapsible **Group** cues, drag & drop in and out of groups
- **QLab numbering**: free, unique numbers, automatic numbering that fills the gaps, a **Renumber** tool
- **Copy / Cut / Paste** cues (also between shows and windows), **Paste properties** onto several cues, a **multiple inspector** to edit the selected cues together
- **Search** (Ctrl+F) every list and cart by number, name, file, text or notes; **editing in the list** of number, name, pre-wait, duration and post-wait (double-click, F2 for the name, Tab to move to the next cell)
- **Undo / Redo**, **Edit / Show** modes (in Show mode the cue list is locked); **workspace passcode**: the show opens in Show mode and going back to Edit mode takes the passcode (saved as a hash, never in clear text); in Show mode the settings can only be looked at
- **Cue templates** (as in QLab): right-click a cue → "Use as the template"; new cues of that type start from its settings (levels, fades, outputs, effects, second trigger…, not file, number, name or triggers). They are listed and removed in ⚙ Settings → General
- **Broken cues** marked with ✕ (missing file, missing target, invalid slices…) and a **Warnings** window
- **Armed / disarmed** cues, "skip if disarmed", **flagged** cues (⚑), colors and notes for the operator
- **Media that follow the show**: paths are also saved relative to the show, so when the show's folder is moved together with its files CueRider finds them again; **Relink missing files** (searches a folder and its subfolders by name) and **Collect media** (copies the show and all its files to a new folder), including the MIDI files of MIDI cues
- **Media from links** (desktop app): Audio or Video cues from **YouTube, Instagram (posts, reels, stories), TikTok** and the other sites [yt-dlp](https://github.com/yt-dlp/yt-dlp) can read. Paste the links into the list (Ctrl+V) or use "From link…" in the cue menu and in the inspector. yt-dlp is installed separately (`winget install yt-dlp.yt-dlp`; `Gyan.FFmpeg` is also recommended, to join video and audio; for YouTube, yt-dlp also wants a JavaScript runtime, see its documentation): CueRider does not include it and finds it by itself. The files go into a **cache** and the cue keeps the link: files that no open show has used for *N* days (Settings → Files, 30 by default) are removed, and those a show still needs are **downloaded again by hand** (Download again, in the inspector). **Stories** cannot be downloaded again: they stay until you remove them (Collect media takes them along with the show). TikTok, reels and stories need you to **sign in**: do it once in a CueRider window (Settings → Files), or pick a `cookies.txt` file, preferably from a secondary account. Video is downloaded as H.264 + AAC up to the chosen quality (1080p by default), audio as M4A; the source link also goes into the **as-run log** (Source column of the CSV). You need the rights to whatever you broadcast
- Shows saved as `.cuerider` files (JSON) with autosave; shows from earlier versions are converted

### Cue types
| Media | Structure | Control | Network |
|---|---|---|---|
| Audio, Video, Text | Group, Wait, Memo | Fade, Start, Stop, Pause, Load, Reset, Devamp, GoTo, Target, Arm, Disarm | Network (OSC / UDP / HTTP), MIDI (also MSC, SysEx, MIDI files), Timecode (MTC / LTC), Mic (audio input) |

### Timing and sequences
- **Pre-wait → action → post-wait**; **auto-continue** (the next cue starts after the post-wait) and **auto-follow** (at the end of the cue)
- **Group**: Timeline (with a **timeline view** in the inspector: the cues as bars on one axis, dragged to move their start), Playlist (shuffle, loop, crossfade), Start first and enter, Start first, Random
- **Second trigger** (what happens if the cue is already running): nothing, fade and stop, stop, restart, devamp, new instance; **hold to play**. In carts, an audio or video pad held down for 3 seconds (mouse, key, MIDI note, remote control) loops what it plays, without changing the cue; a new tap fades it out and stops it
- **Transitions** between tracks started with GO: crossfade, fade out previous, cut, overlap (duration global or per cue); each cart has its own mode, chosen above the grid
- **Ducking**: a cue can lower the others in its list while it plays
- **Auto-remove** cues that have been played
- **Load to time** (Ctrl+T), workspace **Reset**, **Panic** with a fade (double Esc = immediate stop)
- **Reloading the page does not interrupt playout**: native audio, LTC, video and texts on the outputs carry on and the UI takes them over (On air, pause, stop, fades, log); MTC, held MIDI notes and Web audio resume from where they were. With something on air, F5 asks for confirmation

### Audio and video
- **Native audio engine** (desktop app, Rust): audio cues play outside the WebView, with an immediate start (≈10–20 ms from GO to the output on WASAPI), sample-accurate loops and slices for files of any length, standby cues and carts already prepared in memory, and a **device and output channels** (stereo pair or mono channel) for each bus. **WASAPI** drivers and, when built with the `asio` feature, **ASIO** (see *ASIO* below). The web engine remains for audio from URLs and from videos in formats the native engine cannot read, for rate changes with "preserve pitch", and in the browser
- **Waveform** with draggable start, end and slice markers
- **Play counts** and **slices** with their own play counts (0 = skip, -1 = infinite) + **Devamp**; sample-accurate loops (no gap) for files up to 15 minutes
- Volume, **trim**, pan, **rate** with "preserve pitch", fade in/out, **level envelope** (time/dB points along the cue, repeats included, on both engines)
- **EBU R128 loudness**: measures (integrated LUFS and peak) the part of each file in use, automatically for added files; **Normalize** brings one or more cues to the target loudness (e.g. -23 radio, -16 podcast) with the trim, never above a -1 dBFS peak
- **Fade cues** with an S, linear or parametric (equal power) curve, absolute or relative, on level, pan, rate and opacity
- **Audition**: previews (Preview, V, Space in carts) can play on a separate output, in the headphones, instead of on air
- **Preloaded standby cue**: the standby cue and those chained to it by auto-continue/auto-follow are opened (or decoded, for loops) ahead of time, so GO starts at once
- **Two audio outputs**: *Queue* (e.g. ch5 MUSIC) and *Instant* (carts, e.g. ch6), with separate device, volume and meter, chosen per cue; more buses can be added
- **Audio patches and matrix** (as in QLab): each bus plays through a *patch* (a device, up to 16 cue outputs and a crosspoint matrix from outputs to device channels); each audio/video cue has its own **matrix** of file channels × outputs, with a level per output, which a Fade cue can fade; output levels can be tied in **gangs** (same letter: they move together). **Multichannel** files (5.1, 4.0…) keep all their channels (up to 16); left untouched they play mono on every output, stereo L/R
- **Audio inputs and Mic cues**: microphones, lines and phone hybrids from an audio interface (WASAPI, or ASIO on the same driver as the outputs) and **DAW tracks** through the **"CueRider Send"** CLAP plugin (DAW slots 1…16, the track name reaches CueRider); a Mic cue sends an input to a bus with level, pan, matrix, fades, ducking and Panic, until it is stopped. Inputs are set up in ⚙ Settings → Audio, with meter and status
- **Effects** (desktop audio engine): effect chains on each **bus** (after the mix, before the volume), each **input** and each audio, video and Mic **cue** (on the file's channels, before the fader). Built in: 8-band **parametric EQ** with a draggable curve, **compressor**, look-ahead **limiter**, **gate**, **delay**; gain reduction meters, bypass, drag to reorder, values that change live. External **CLAP and VST3 plugins** (for VST3 also the installed `.vstpreset` presets, in the preset menu) with their own window and their parameters as sliders: they run in a separate process (`cuerider-fxhost.exe`), so a plugin that crashes does not stop CueRider (the effect passes the sound dry and the host restarts by itself), at the cost of about one device block of latency. Plugin state is saved in the show. Plugins are looked for in the standard CLAP and VST3 folders and in those added in ⚙ Settings → Audio. **Fade cues** also move effect parameters (built-in and CLAP) of a cue, a bus or an input. **Presets** for every effect: some included, others saved on this computer or in the show (they can be exported and imported), plus **the CLAP plugins' own presets** (preset discovery). Mic cues in standby and in carts start their plugins ahead of time. **Latency compensation**: a file cue with effects that delay the sound (plugins, the limiter's look-ahead) reads the file ahead and plays on time; buses on the same device are aligned to the slowest and native video follows the sound being heard. The built-in effects sound the same in the **Web engine** (AudioWorklet with the same DSP); there, CLAP plugins pass the sound dry, with a warning
- **Native video output window** (desktop app, Rust): Media Foundation decoding, Direct3D 11 drawing at the monitor's refresh rate, DirectWrite text; in a window or **full screen on a monitor of your choice** (Settings → Video, or F / double-click on the window). A video whose sound is on the native engine follows that voice's clock: picture and sound do not drift apart. Formats: those of Windows (MP4/MOV H.264, HEVC with the extension, WMV, AVI, MKV…)
- **Still pictures** (PNG, JPEG, GIF, BMP, TIFF, WebP) in Video cues: they stay on air until stopped or for the chosen duration, with fades, opacity and geometry, on windows, NDI, OBS and web outputs
- **Video geometry** (as in QLab): position, scale (with or without a locked ratio), rotation, crop and layer of every Video and Text cue, the same on windows, NDI, OBS and web outputs; animated with **Fade cues** (absolute or relative, with their own curve). In the inspector the preview can be dragged (move, scale, rotate) and changes reach the outputs at once while the cue is on air. Texts can be cropped too. Picture-in-picture: a video shrunk into a corner on a higher layer
- **Video buses**: windows (windowed or projected on a screen), **NDI** sources on the network, sources of the **CueRider plugin for OBS** (picture shared on the graphics card, no copy; the plugin is included and installed from Settings → Video) and web outputs; each bus can be turned off without losing its settings
- **Audio to OBS and web outputs**: an audio bus can have "OBS · name" (the CueRider source in OBS) or "Web output · name" (the output's page) as its device: every cue on that bus goes there, audio or video
- **Audio to REAPER (and other DAWs)**: an audio bus with the "DAW plugin" device plays in the "CueRider" CLAP plugin placed on a track (Bus parameter): memory shared between the two processes, no network and no driver, ~15 ms plus one DAW block, clocks kept aligned by the plugin; it is installed from Settings → Audio
- **Web outputs** (as many as needed, each at its own address `http://127.0.0.1:7531/out/<id>`: an OBS browser source, another screen or PC), for video and **Text cues** (lower thirds, titles)
- **On air** panel with elapsed/remaining time, clickable progress bar, ⏮ / -10 s / +10 s, pause, panic per cue

### As-run log
- Every audio, video and text cue that went on air (previews do not count) is logged with its start and end time, actual duration and outcome (completed / stopped), one file per day
- **Log** window (Ctrl+L) with a day picker, filters by type and text, and **CSV export** (separated by `;`, opens in Excel) for music reporting

### External control
- **QLab-compatible OSC** on UDP/TCP 53000 (replies on 53001): works with the QLab module of **Bitfocus Companion / Stream Deck**. Besides the commands, it reads and **sets cue parameters** at QLab's addresses: `/cue/{n}/level` (main level, or `row column dB` for outputs and matrix crosspoints), `sliderLevel`, `sliderLevels`, `pan`, `trim`, `rate`, `preWait`, `postWait`, `duration`, `fadeIn`, `fadeOut`, `startTime`, `endTime`, `playCount`, `infiniteLoop`, `opacity`, `text`, `translationX/Y`, `scaleX/Y`, `rotation`, `layer`, `continueMode`, `colorName`…; numeric values are incremented with `/+` and `/-` (e.g. `/cue/1/level/+ 3`). Level, pan, matrix, rate, opacity and geometry reach what the cue has on air at once (rate too, on the native engine; the cue's final fade out stays). In Show mode OSC can only change these live values, the rest of the cue list stays locked. Beyond QLab, `/cue/{n}/loop` loops what the cue is playing (if it is not running, it starts looped)
- **Network triggers** per cue: an OSC address (with arguments, if needed) or a UDP text arriving on the OSC port starts the cue; "Learn" uses the last message received
- **MIDI triggers** (Note On/Off, CC, Program Change, "Learn") and workspace GO / Stop / Pause from MIDI; **MIDI Show Control in** (GO, STOP, RESUME, LOAD, ALL_OFF, RESET, GO_OFF, where the Q number = the cue with that number; device ID in ⚙ Settings → Control)
- **Wall-clock triggers** with days of the week (e.g. the news jingle at 12:00:00)
- **Timecode**: cues triggered by incoming **MIDI Time Code** or **LTC** (read from a channel of an audio input, at any frame rate and speed) (⚙ Settings → Control; only what the timecode runs across starts, a jump does not start the cues it skipped) and **Timecode cues** that generate **MTC** on a MIDI output or **LTC** as audio on a bus (24, 25, 29.97 DF, 30 fps)
- **Network cues** to send OSC commands (with a menu of ready-made QLab / CueRider commands), UDP text (with a choice of line ending) or HTTP requests to other systems
- **MIDI cues** (Note On/Off, CC, Program Change, **MIDI Show Control**, **SysEx**, or a **MIDI file** (.mid) played on the output with pause and stop) to a MIDI output, with **"Hold"**: the cue stays active and sends Note Off / CC 0 when it is stopped (mixer fader start); default output and a test button in ⚙ Settings → Control

## Shortcuts (as in QLab, Ctrl instead of ⌘)

| Key | Action |
|---|---|
| Space | GO (in carts: preview the selection) |
| Esc / Esc Esc | Panic: fade out and stop everything / stop at once |
| `[` / `]` | Pause all / Resume all |
| P · S · V · L | Pause/resume · Panic · Preview · Load the selection |
| ↑ ↓ | Selection |
| Ctrl+Shift+↑ / ↓ | Playhead |
| `=` / `-` | Next / previous sequence |
| Ctrl+1 · 3 · 5 · 7 · 8 · 0 | New Audio · Video · Text · Fade · Network · Group cue (with a selection: group it) |
| Ctrl+Z / Ctrl+Shift+Z | Undo / Redo |
| Ctrl+C / X / V | Copy / Cut / Paste cues |
| Ctrl+Shift+V | Paste properties onto the selected cues |
| Ctrl+F · F2 | Search for a cue · Rename the selected cue |
| Ctrl+L | As-run log |
| Ctrl+R · Ctrl+T · Ctrl+B · Ctrl+I | Renumber · Load to time · Warnings · Inspector |
| Ctrl+Shift+] / [ | Show mode / Edit mode |
| Alt+↑ / ↓, Enter, Del, Ctrl+D | Move, playhead to the selection, delete, duplicate |
| Ctrl+N / O / S / Shift+S | New / Open / Save / Save as |

## Web outputs (OBS and others)

A web output is a page with a transparent background that shows the Video and Text cues sent to it. Web outputs are added, renamed and removed in ⚙ Settings → Video; each has its own URL (`http://127.0.0.1:7531/out/<id>`) and connection status.

1. In OBS add a **Browser Source** with the output's URL, 1920×1080 (or open the URL full screen in a browser).
2. Tick **"Control audio via OBS"** to have the video's sound in the OBS mixer (*Embedded* audio output).
3. In Video or Text cues choose the **video output**: the output window or one of the web outputs.

Use a single browser source per output (it can be reused in several scenes). The first output of shows created earlier is still called `obs`, so `http://127.0.0.1:7531/obs` keeps working. The server only listens on 127.0.0.1; if port 7531 is taken it uses the next free one.

## Bitfocus Companion / Stream Deck

Add the **Figure 53 QLab** connection with the IP address of the PC running CueRider (port 53000; TCP recommended).
If you set a passcode in ⚙ Settings → Control, enter it in Companion too.

## Remote control from a phone or tablet

In ⚙ Settings → Control → **Remote control**, turn on the server (port 7700) and add an **access key** for each device, with its permissions:
- **View only**: lists, standby cue, what is on air;
- **Operator**: GO, stop, pause, panic, playhead, starting and stopping single cues (carts too) and level faders for the cues on air (they only change what is playing: the cue in the list stays as it was; over OSC it is `/cue_id/{id}/liveLevel dB`);
- **Full control**: everything an OSC client with the passcode can do, network triggers included.

Scan the key's **QR code** with the phone (same network) or send it the link: the key comes after the `#`, and the phone remembers it and removes it from the address bar. Replacing a key disconnects whoever had the old one at once; deleting it disconnects all its devices. Each key works for **one device at a time**: if another one uses it, the first is disconnected and says so (with "Use here" it takes the key back), so a copied link is noticed right away. The keys stay on this computer, not in the show file. Stop and Panic ask for a second tap.

The remote control server is separate from the web outputs' one: only the remote control page can be reached from the network, not the media files. The connection is not encrypted, so only use it on networks you trust.

## Automated checks

Besides the unit tests, `cargo test --lib` (in `src-tauri`) also checks:
- **real CLAP plugins**: if Surge XT and Surge XT Effects are installed, the test loads them in the separate host and checks sound, parameters, saved and reloaded state, and the plugin's presets. With CueRider Send it checks that a cue with plugins plays on time, sample by sample;
- **video rendering**: it draws a moved, rotated and cropped picture (and an NV12 frame) off screen with Direct3D 11 and checks its pixels.

## Development

Requirements: Windows, Node 22.12+ or 24, [Rust](https://rustup.rs) 1.90+ and the [Tauri prerequisites](https://tauri.app/start/prerequisites/) (on Windows: WebView2 and the MSVC Build Tools).

```bash
npm install
npm test              # model and engine tests (Vitest)
npm run tauri:dev     # desktop app
npm run dev           # UI only, in the browser (media files last for the session only)
npm run tauri:build   # installers, in src-tauri/target/release/bundle
```

### Builds and releases

GitHub Actions builds and tests every push and pull request ([build.yml](.github/workflows/build.yml)) and keeps the Windows installers as artifacts. A version tag publishes them as a release ([release.yml](.github/workflows/release.yml)):

```bash
npm run bump -- minor             # or patch, major, 1.4.0
git commit -am "Version 0.2.0"
git tag v0.2.0
git push origin main v0.2.0
```

These installers are built without ASIO and include the licenses of the third-party software.

### ASIO

The native engine supports ASIO drivers (a few milliseconds of latency, all the interface's channels in one device), but this has to be enabled at build time because it needs **Steinberg's ASIO SDK**, which is not included in the repository:

1. Download the SDK from <https://www.steinberg.net/asiosdk>, accept its license and extract it (e.g. to `C:\SDK\asiosdk`).
2. Install LLVM/clang (needed to generate the bindings) and, if it is not in the PATH, set `LIBCLANG_PATH` (e.g. `C:\Program Files\LLVM\bin`).
3. Set `CPAL_ASIO_DIR` to the SDK folder and build with the feature:

```powershell
$env:CPAL_ASIO_DIR = "C:\SDK\asiosdk"
npm run tauri:dev:asio
npm run tauri:build:asio
```

Without `CPAL_ASIO_DIR`, the `asio-sys` build downloads the SDK by itself: it is better to set it, so that you are the one accepting the license. ASIO devices appear in *Settings → Audio* next to the WASAPI ones (labelled "ASIO"); the block size is chosen there or in the driver's panel. A process can only open one ASIO driver at a time: all buses on ASIO must use the same interface.

ASIO drivers are listed by name, read from the registry, without loading them; only the one chosen for a bus is loaded. This is why `src-tauri/vendor/cpal` is a copy of cpal 0.17.3 with a single change (search for `CueRider patch`): the original version, to open an ASIO device, loads every installed driver one after the other, and some open a window when loaded. When cpal is updated the change has to be carried over (or dropped, if it lands upstream).

To try the engine on a driver without opening the app (quietly, at -60 dB), from `src-tauri`: `CUERIDER_TEST_DEVICE="Studio USB ASIO" CUERIDER_TEST_BUFFER=128 cargo test --features asio --lib audio::tests -- --ignored --nocapture`. It prints the devices, the output latency and the time from GO to the output (`CUERIDER_TEST_OUT=2` plays on outputs 3-4).

## Architecture

- `src/model/` — pure, tested model: cue tree, file migration, numbering, undo/redo, broken cues
- `src/engine/runtime/` — playback engine (QLab timing, groups, transport cues, second trigger, ducking), tested with fake timers
- `src/engine/` — audio voices (`MediaVoice`, sample-accurate `BufferVoice`), slices (`segments`), fade curves, audio buses, waveform, video and web outputs, OSC, MIDI, wall-clock triggers
- `src/stores/` — show state (Pinia) and the link between runtime and interface
- `src/components/` — interface (cue list, cart, tabbed inspector, dialogs)
- `src/output/` — page of the web outputs (and of the output window in the browser version)
- `src/remote/` — page of the remote control
- `src/i18n/` — translations (`it.ts` and `en.ts` must have the same keys)
- `src-tauri/src/audio/` — native audio engine: `mod.rs` (cpal devices, bus routing, commands), `mixer.rs` (real-time mix, no allocations or locks), `source.rs` (streaming decoding with symphonia + rubato resampling), `plan.rs` (slices and loops, twin of `segments.ts`), `curves.rs` (fade curves); `src-tauri/vendor/cpal/` is cpal opening a single ASIO driver
- `src-tauri/src/audio/fx/` — the engine's effect chains: built-in effects (EQ, compressor, limiter, gate, delay) and plugin segments to the host
- `src-tauri/src/video/` — native output window: `player.rs` (Win32 window, layers, full screen), `decode.rs` (Media Foundation, one thread per video), `gpu.rs` (Direct3D 11, NV12 → RGB), `text.rs` (DirectWrite), `timeline.rs` (slices and loops on the time axis), `mp4.rs` (edit lists)
- `src-tauri/src/` — `obs.rs` (web output server), `osc.rs` (QLab OSC + Network cues), `remote.rs` (remote control: page, keys, WebSocket), `media.rs` (waveform, missing files), `lib.rs` (WebView2 permissions)
- `obs-plugin/` — plugin for OBS Studio (Rust, links to obs.dll without an SDK): the "CueRider" source opens the shared textures of an OBS bus and passes its audio to the mixer; built by `src-tauri/build.rs` and included in the app
- `daw-plugin/` — CLAP plugin for REAPER and other DAWs (Rust, hand-written CLAP ABI): reads the audio bus from shared memory, resamples to the DAW's rate and corrects the drift between the clocks; built by `src-tauri/build.rs` and included in the app
- `fx-host/` — plugin host (`cuerider-fxhost.exe`, Rust + `clap-sys` and `vst3`): loads CLAP and VST3 effect plugins in a separate process, runs them on audio segments in memory shared with CueRider, opens their windows and saves their state; built by `src-tauri/build.rs` and included in the app
- `shm-proto/` — the shared memory protocol between the app, `fx-host`, `obs-plugin` and `daw-plugin` (`#[repr(C)]` layouts, magic numbers, names, clock in ms): a single copy, used by all four as a `path` dependency

## License

CueRider's code is released under the [MIT](LICENSE) license. Exceptions and things to keep in mind:

- `src-tauri/vendor/cpal` is a modified copy of [cpal](https://github.com/RustAudio/cpal), under the [Apache 2.0](src-tauri/vendor/cpal/LICENSE) license; the changes are marked with `CueRider patch`.
- The npm and Rust dependencies keep their own licenses (mostly MIT and Apache 2.0, some MPL 2.0).
- **ASIO**: Steinberg's SDK is not included. It is available under a proprietary license (with a signed agreement) or under the GPL v3: whoever distributes an executable built with the `asio` feature has to comply with one of the two. The normal build (`npm run tauri:build`) does not use it.
- The **NDI** runtime and **yt-dlp** are not included: they are installed separately, under their own licenses.

CueRider is an independent project, not affiliated with or endorsed by Figure 53 (QLab), Steinberg (ASIO, VST), Vizrt (NDI), the OBS Project, Cockos (REAPER), Bitfocus or Elgato (Stream Deck). Trademarks belong to their respective owners.
