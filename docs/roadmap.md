# Roadmap and decisions

## Decisions so far

- **Rust.**
  - Real-time audio can't afford garbage-collector pauses.
  - DeepFilterNet's own runtime is Rust.
  - `awpro`, the headset controller, is Rust too.
- **The first target is one machine and one headset.** That's a Core Ultra 5
  125U laptop on Arch Linux with PipeWire, and a Dell Alienware Pro Wireless
  headset. Cross-platform comes later, but the core stays free of
  Linux-specific code so it remains possible.
- **Recording before and after is part of the app, not a side tool.**
  Iterating means recording raw once, rendering chain versions offline, and
  comparing them on the same audio.
- **The chain is a file:** a versioned description of the stages and their
  settings, so each version can be compared, kept and reverted.
- **No Python in the tooling:** shell, ffmpeg and gawk for scripts, Rust for
  the rest. Every model candidate ships ONNX, so no Python export step is
  needed.
- **PipeWire through pipewire-rs for now, pipewire-native later.**
  - pipewire-rs wraps PipeWire's C library. Building it needs `clang`, to
    read PipeWire's C headers; running fabrial doesn't.
  - [pipewire-native](https://docs.rs/pipewire-native/latest/) is PipeWire's
    own Rust client, meant to become the official Rust API. Version 0.2.0
    (September 2026) can't send or receive audio yet.
  - **Switch when it can carry audio.** All the PipeWire code lives in
    `crates/pipewire`, so the switch only rewrites that crate. The chain
    and the hand-off to its thread (`fabrial_core::live`) don't depend on
    PipeWire.
- **Apps keep picking the headset, as with EasyEffects.** fabrial will move
  the recording streams onto its virtual mic itself. Unlike EasyEffects, it
  will only move the streams that asked for the headset.
- **Recordings and model files are never committed.**
- **One binary, one package, with a tray icon.** Being easy to install is
  the edge over EasyEffects, so the window ships in the same binary. The
  service shows the tray icon itself. The popup is a second process of the
  same binary, opened by a click and gone when it closes:
  - a crash in the window, or in the GPU driver, can't cut the mic;
  - the service starts with PipeWire, before any graphical session, and
    keeps its main thread for PipeWire's loop;
  - the window's GPU memory is only taken while it's open.
- **The window is GPUI** (Zed's UI library); the tray icon is
  [ksni](https://github.com/iovxw/ksni) (StatusNotifierItem, pure Rust,
  no GTK).
  - GPUI draws on the GPU, so a live spectrum is cheap.
  - On Wayland, it opens a layer-shell surface: the popup appears by the
    tray, over every window, on the desktops that support it (KDE,
    Hyprland, Sway, COSMIC). GNOME gets a small ordinary window.
  - The `gpui` crate on crates.io is a year old, from before layer shell.
    fabrial uses `gpui-pre`, a recent snapshot of Zed's, pinned.
  - Plain GPUI, without a component library: the popup needs tabs, cards,
    switches and a chart, all simple, and in its own style.
    gpui-component would bring an editor's worth of dependencies
    (tree-sitter, an LSP client, an audio library) for parts restyled
    anyway.

## Phases

### 0. Measure the current setup (now)

- Done: `scripts/record-take.sh` and `scripts/analyze-take.sh`, and the
  first take.
- Next: more takes, now recorded by fabrial in every call. Still wanted: one
  with the headset's noise reduction on, and a loud moment.

### 1. Replace EasyEffects on Linux

- **Done: the chain, offline.**
  - `fabrial render` runs a recorded take through a chain file.
  - `chains/awpro-v3.toml` copies EasyEffects' preset, and
    `scripts/compare-render.sh` shows it matches. See
    [the copy](reference-chains.md#the-rust-copy-chainsawpro-v3toml).
  - There's also a limiter, for the planned fixes.
- **Done: the virtual mic.**
  - `fabrial run` runs a chain live and offers the result as a mic named
    "fabrial". `scripts/live-check.sh` shows it sends what the offline
    render sends (see [the copy](reference-chains.md#live)).
  - It moves the apps that record from the headset onto its mic, and puts
    them back on exit. It replaced EasyEffects in a real call on
    2026-11-18.
  - An Arch package (`packaging/arch`) runs it as a user service that
    starts with PipeWire.
  - **Delay:** the chain's thread adds one block (21 ms with PipeWire's
    usual 1024-sample block) on top of the chain's own 20 ms. So fabrial's
    mic lags EasyEffects' by about 21 ms.
  - **CPU:** it depends on what the mic hears. DeepFilterNet, nearly all of
    the chain's cost, runs only part of its model on a quiet room (about 1%
    of a core live), and all of it when there are voices to remove: up to
    39% of a core over 10 s on the busiest stretch of a take. The longest
    run seen at full speed was 23 ms, of the 21 ms a block allows.
  - **A busy laptop:** at an ordinary priority, the chain waited its turn
    (just after boot, during builds) and the call skipped. It now runs at
    real-time priority (rtkit, one step under PipeWire's audio threads),
    and the service never swaps. With all 14 cores busy for a minute, the
    old build skipped 21 s of that minute in 50 gaps, with runs of up to
    1.9 s; the new one skipped nothing and matched the offline render.
  - **A slow laptop: the noise removal steps aside.** On 2026-11-30 a
    coworker talked loudly behind the user during a call. Between words
    the call was clean, but the voice cut a lot. For four minutes the
    chain took 60–99% of a core, with runs of up to 105 ms: 35 to 143 gaps
    every 10 s, and up to 2 s of sound thrown away. The voice behind made
    DeepFilterNet run in full, on a laptop that was slowed down: Docker
    containers had just started, and its fast cores slow down for heat
    often (18,000 times in the first hour of the next morning).
    Real-time priority doesn't help when the core itself is slow. Now,
    when the chain leaves two gaps within 2 s, DeepFilterNet steps aside:
    the chain sends the room, softened by the rest of the chain, but the
    voice whole. It tries again after 10 s, then waits longer each time it
    is still too slow, up to a minute.
    `scripts/live-check.sh` replays this with `SLOWER=4` (the chain made 4
    times slower): 188 gaps in a minute without the fallback, 4 with it.
    Made twice as slow, the chain sometimes keeps up (it took up to 74% of
    a core without a gap) and sometimes doesn't. Each failed retry costs
    about two short gaps.
  - **A gap at startup:** each start has one short gap, then none.
- **Next: question each stage before adding new ones.**
  `scripts/stage-report.sh` shows what each stage really does. In awpro-v3,
  the expander is set too low to catch the nearby voices it's there for,
  and the compressor is a fixed +15 dB boost that clips (see
  [what each stage does](reference-chains.md#what-each-stage-does)). Each
  change is checked on the same takes, with numbers, then by ear at
  matched loudness, since the louder version always sounds better. The
  [planned fixes](reference-chains.md) come after, where they still make
  sense.
  The reviewed chain grows in `chains/awpro-v4.toml`: so far, a gentle
  gate that keeps the edges of phrases, and a compressor and limiter that
  even out the voice without clipping, and a tidied EQ; a de-esser
  wasn't needed. Later: DeepFilterNet's attenuation limit (it cuts the
  fading ends of phrases), once a voice cut is heard.
- **Done: calls record themselves** (`fabrial run --record`): the mic and
  what fabrial sent, aligned, only where its output is audible plus now and
  then a sample of background noise it removed, up to a size. Each call
  is a take for `fabrial render` and the scripts. Every stage's output comes
  from rendering it (`--taps`), and with every call recorded, a rolling
  buffer saved by a shortcut is no longer needed.
- **Done: a tray icon and a popup** (see the README's Live section).
  - **The icon** is a tuning fork, drawn by the service itself. While you
    talk, its outline turns light blue, it brightens with the level
    fabrial sends, and it rings (waves on each side). A badge of one to
    three bars shows the room's noise; an amber dot, the noise removal
    stepped aside; a stroke, no sound from the mic.
  - **The popup** is `fabrial popup`, the same binary, started by a
    click. Three tabs, details hidden until asked for: Live (the spectrum
    of the mic and of what's sent, as two lines; whether you talk; the
    apps listening), Chain (each stage's level, its settings on a click),
    Settings (recording and moving apps, switched while fabrial runs).
  - **What the service gives it,** over a socket: the levels before and
    after each stage, measured by the chain's thread without locks; the
    spectrum, worked out on another thread only while a popup is open;
    the noise removal's state and next try; the apps, CPU, delay, gaps.
  - **Placing it:** layer shell puts it over every window, by the screen's
    edge. Hyprland doesn't give a new layer surface the keyboard, and no
    layer surface hears of clicks elsewhere, so an invisible surface
    under it catches them, as panels do for their menus. Some panels
    (Quickshell's) don't say where the click was: the surface under the
    pointer learns it as it appears, and the popup opens there.
  - **It found a bug in recording:** a call was "an app reads fabrial's
    mic", but PipeWire reads it all the time (it shares the mic's node
    group), so on a test mic a call started 8 s before any app listened.
    A call is now an app linked to fabrial's mic.
  - **Still to tune:** talking means fabrial sends more than -45 dBFS,
    and the noise bars sit at -70, -60 and -50 dBFS on the mic between
    phrases, from the first take only.
- **Offline render:** any chain version on any raw take.
- **Analysis in the app:** what `analyze-take.sh` does today, plus DNSMOS
  (Microsoft's quality predictor, itself an ONNX model).
- **Packaging:** declared in `~/dotfiles` as its own module (`pkg: {git, ref,
  path}`), with the service enabled. EasyEffects stays installed, but no
  longer starts.

### 2. Better models

- **Candidates:** DPDFNet-2 and -4 (16 kHz, Apache-2.0), FastEnhancer-B and -T,
  GTCRN. See [research](research.md).
- **Comparison:** same takes, blind A/B, plus measured CPU cost on the 125U.

### 3. Headset integration (through awpro)

- **Read the headset's mic noise reduction** at startup and whenever it
  changes. It turns itself back on when the headset restarts.
- **Suggest turning it off** if the takes show it does more harm than good, or
  turn it off automatically when the user allows it.
- **Groundwork:** this needs awpro's protocol code available as a library
  crate.

### 4. Voices nearby

- **Speaker-steered gate:** enroll the user's voice and hold the gate closed
  when the speech isn't theirs.
- **VoxLock:** benchmark it.
- **Longer route:** train a personalized DeepFilterNet/DPDFNet variant.

### 5. Other headsets and systems

- **Per-headset profiles,** picked by USB ID.
- **macOS:** an AudioServerPlugIn virtual mic.
- **Windows:** a VST2 build for Equalizer APO first, a signed driver only if
  it proves worth it.
- **Light mode:** FastEnhancer-T or GTCRN for weak laptops.
- **Call apps' own settings:** fabrial knows which apps it moves. For each
  known one, it should suggest the settings that keep the app from
  processing the voice a second time. For example: Discord's Studio input
  profile turns off its noise suppression and gain control. Teams exposes
  no such setting.
