# fabrial

A microphone enhancer for calls: it removes the noise around you, shapes your
voice, and offers the result as a virtual microphone that any app can use.

**Status: early.** The Rust chain copies the current setup (EasyEffects). It
runs offline on recorded takes, or live as a virtual microphone that apps
are moved onto. Using it in real calls comes next. See
[the roadmap](docs/roadmap.md).

## Goals

- Replace EasyEffects for one headset (Dell Alienware Pro Wireless) on Linux
  with PipeWire: first the same chain, then better models.
- Record before and after on every change, so versions can be compared on the
  same audio, by ear and by numbers.
- Later: other headsets, Windows and macOS, and a light mode for weaker laptops.

## Chains

A chain is a TOML file: the rate it runs at, then its stages in order
(`chains/` holds the ones in use). Render a recorded take through one:

```sh
cargo build --release
target/release/fabrial render <take-dir> --chain chains/<name>.toml \
  [--from 4:00 --to 6:00] [--taps]
```

It writes `<take>/renders/<chain>[-<from>-<to>]/`:

- `out.wav`: what the virtual microphone would have sent.
- `taps.wav` (with `--taps`): the input, then each stage's output, one
  channel each.
- `render.txt`: the stretch, each stage's delay, and the speed.

Every file has the chain's delay removed, so it lines up with the raw input
sample for sample.

## Live

```sh
target/release/fabrial run --chain chains/<name>.toml [--mic <node name>]
```

It reads the default mic and offers the chain's output as a mic named
"fabrial" (`fabrial_source` in PipeWire), until Ctrl+C. Every 10 seconds it
prints the CPU the chain takes, the buffer it adds, and any gaps.

- **`--mic`** reads that mic and no other: if it's missing, fabrial stops
  with an error instead of reading the default one.
- **`--name`** changes the name, `fabrial_check` for example, so a second
  run (a test) can go next to the one in use. It must read another mic.
- **A muted mic** sends digital silence. After a second of it, the chain
  stops running until sound comes back, so a muted mic costs almost no CPU.
- **A laptop too slow for the chain** (hot, or busy): when the chain
  leaves two gaps within 2 s, the noise removal steps aside for 10 s, and
  longer if it's still too slow when it comes back. The room comes
  through, but your voice doesn't cut. The log says how long it was
  skipped.
- **The tray icon**, a tuning fork, shows what fabrial does: grey when no
  app listens, blue in a call, light blue and ringing while you talk,
  with bars for the room's noise and an amber dot when the noise removal
  stepped aside. Hovering names the apps listening. Without a panel to
  show it, fabrial runs without it; `--no-tray` leaves it out.
- **A click on the icon opens a popup**, under the icon:
  - Live: the spectrum of the mic and of what fabrial sends, whether you
    talk, the apps listening; levels, room noise, delay, CPU and gaps
    behind "Details".
  - Chain: each stage with its level; a click shows its settings and its
    levels in and out. The noise removal turns amber when it steps aside.
  - Settings: recording calls and moving apps, switched while fabrial
    runs, and a link to the recordings; where the tabs go (top, bottom,
    or auto: on the side nearest the tray icon). They're saved in
    `~/.config/fabrial/<name>.toml`: once flipped there, a switch wins
    over `--record` or `--no-move`, which only give the defaults.

  It's `fabrial popup`, the same binary, reading what the service sends
  over `$XDG_RUNTIME_DIR/fabrial/<name>.sock`. Esc or a click elsewhere
  closes it. On Wayland it opens over every window, by the screen's
  edge (layer shell); on GNOME, which can't, as a small window.

Apps keep picking the headset. Whenever an app records from the mic fabrial
reads, fabrial moves it onto its own mic, and puts it back on exit. It
leaves alone the streams that refuse to move (recorders such as
`scripts/record-take.sh`), level meters, and streams on other mics.
`--no-move` turns this off.

Next to EasyEffects: the apps that WirePlumber already sends to EasyEffects'
mic stay there. Quit EasyEffects, and they come back to the headset, then
to fabrial. WirePlumber remembers each app's mic, so they also go straight
to fabrial the next time it runs, and to the headset when it doesn't.

Building it needs `clang` and PipeWire's headers (Arch's `libpipewire`, which
`pipewire` pulls in).

### As a service

`packaging/arch/PKGBUILD` builds an Arch package from the checkout it sits
in. The package holds the binary, the chains (in `/usr/share/fabrial/chains/`)
and a user service, `fabrial.service`, which starts and stops with PipeWire
and restarts after a failure:

```sh
systemctl --user enable --now fabrial
journalctl --user -u fabrial    # the mic it reads, the apps it moves, problems
```

As a service, it only logs a line when something goes wrong: gaps, lost
audio, the mic going silent. It runs `awpro-v4`. To go back to `awpro-v3`,
or use another chain, override `ExecStart` with
`systemctl --user edit fabrial`.

### Recording calls

fabrial can record each call: what it got from the mic and what it sent,
so a moment that sounded wrong can be heard again, measured, and run
through another chain. It is off by default, also in the service: it
records the people around you, not only you. Turn it on with the popup's
switch, which is saved; or by default with `fabrial run --record`, and for
the service:

```sh
systemctl --user edit fabrial
# [Service]
# Environment=FABRIAL_RECORD=1
```

- **Where:** `~/.local/share/fabrial/recordings` (`$XDG_DATA_HOME`), or
  `--record-dir` (`FABRIAL_RECORD_DIR`).
- **When:** while an app is linked to fabrial's mic (level meters aside),
  and recording is on; switched off, the call ends at once. Each call gets
  a folder named after its start, with `raw.flac` and `processed.flac`
  (48 kHz, aligned sample for sample), `passages.txt` and `chain.toml`. It
  works as a take: `fabrial render <folder>` and the analysis scripts take
  it as it is.
- **What:** only where fabrial's output is audible (your voice, or what got
  through), with a second before and after; passages closer than two
  seconds join. And, at most every five minutes, ten seconds of background
  noise the chain removed (the mic above -60 dBFS while fabrial sends
  silence), to try other settings on. `passages.txt` says where each
  passage sits in the files, its time of day and why it was kept.
- **How much:** 5 GB of calls by default (`--record-max-gb`, or
  `FABRIAL_RECORD_MAX_GB`), about 19 hours of kept audio; the oldest calls
  go first. Only folders it made are ever deleted.

## Scripts

- `scripts/record-take.sh [label]` records the headset's raw mic and what
  the call app receives (fabrial's mic, or EasyEffects'), side by side,
  until Ctrl+C, into `~/Documents/mic-takes/<date>-<label>/`, with the chain
  in use and the headset's state every 10 s.
- `scripts/analyze-take.sh <take-dir>` compares the two: levels, clipping,
  loudness, how each input level is treated, what got through between your
  words, and spectrograms.
- `scripts/compare-render.sh <take-dir> <render-dir>` compares a render with
  what EasyEffects sent for the same stretch, sorted by raw level, with
  spectrograms of the raw input, the render and EasyEffects.
- `scripts/stage-report.sh <render-dir>` shows what each stage of the chain
  does, from a render made with `--taps`: how much it changes the level, by
  raw input level and on your voice, how even your voice comes out, where
  peaks pass full scale, what's left between your words, what it does to
  the ends and starts of your phrases, and the loudness after each stage.
- `scripts/live-check.sh <take-dir> [chain] [from] [seconds]` plays a stretch
  of a take as a fake mic, runs `fabrial run` on it, and compares what the
  "fabrial" mic sent with the offline render. It doesn't touch the real mic,
  and runs next to a fabrial in use. `SLOWER=4` makes the chain 4 times
  slower, as on a laptop that overheats; `NO_LIGHT=1` keeps the noise
  removal on however slow it gets.

Recordings never go into this repo: they hold the voices of people nearby.

## Docs

- [Roadmap and decisions](docs/roadmap.md)
- [Research: models, products, virtual microphones](docs/research.md)
- [Reference chains](docs/reference-chains.md): the EasyEffects preset in use
  and the "radio voice" chain it is compared with
- [Takes](docs/takes/): what each recording showed

## The name

In Brandon Sanderson's *Stormlight Archive*, a fabrial is a gemstone device
built around a captured spren; its casing decides what the spren does. Here
the casing is the effects chain, and the spren is whichever model you load.

## License

MIT
