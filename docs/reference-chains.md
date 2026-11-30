# Reference chains

The app's first job is to reproduce the chain in use today, then to improve it.
Both chains below are the starting points.

## awpro-v3: the EasyEffects preset in use

File: [`reference/easyeffects/awpro-v3.json`](../reference/easyeffects/awpro-v3.json).
The live settings saved with the 2026-11-17 take match it.

| # | stage | settings |
|---|---|---|
| 1 | DeepFilterNet3 **low-latency** (LADSPA 0.5.6, 48 kHz) | attenuation limit 80 dB (at most 80 dB of reduction; 100 turns the limit off), post-filter beta 0.02, min/max processing thresholds -10 / 30 (ERB) / 20 (DF) dB |
| 2 | expander (LSP), downward | threshold -50 dB, ratio 2:1, attack 15 ms, release 150 ms, knee -6 dB, RMS detection |
| 3 | equalizer (LSP), IIR, 5 bands | high-pass 50 Hz · low shelf 90 Hz +3 dB · bell 425 Hz -2 dB (Q 1) · bell 3.5 kHz +3 dB (Q 0.7) · high shelf 9 kHz +2 dB |
| 4 | compressor (LSP), downward | threshold -20 dB, ratio 4:1, attack 5 ms, release 75 ms, knee -6 dB, **makeup +15 dB**, RMS detection |

What the settings really do. These come from LSP's source and were checked
against the installed plugins:

- **DeepFilterNet:** Arch's plugin embeds the low-latency DeepFilterNet3
  model, not the standard one.
  - The low-latency model has no lookahead: 10 ms of model delay, plus
    10 ms of buffering in the plugin.
  - When the plugin's worker falls behind, it adds 10 ms more on the fly.
    During the first take, its output drifted 20 ms later over two
    minutes.
  - It outputs digital silence for any 10 ms frame below -70 dB.
- **Dry -80.01 dB is not "off":** EasyEffects only sends 0 at -100 dB, so
  both dynamics stages mix in the unprocessed input at -80 dB.
- **Knee -6 dB:** the curve bends over 12 dB, from 6 dB below the threshold
  to 6 dB above.
- **Sidechain:** the "reactivity" is a 10 ms moving RMS window.
- **Envelope:** attack and release are times to 70.7 % of a step.
- **Release threshold:** it is relative to the threshold. The compressor's
  -40 dB means that, below -60 dBFS, a falling level uses the attack time.
- **Boost threshold and amount:** they do nothing in downward mode.
- **EQ, as built:**
  - The 50 Hz high-pass has an effective Q of 0.85 (LSP uses 2/(1+Q)).
  - The 425 Hz bell dips -2.5 dB at its centre, not -2.
  - The 9 kHz shelf lowers DC by 0.08 dB.
  - The whole EQ comes to +1.5 dB at 50 Hz, +1.8 at 90 Hz, -2.6 at 425 Hz
    and +2.9 at 3.5 kHz.

### The Rust copy: `chains/awpro-v3.toml`

**Each stage against the real LSP plugin:** I fed both the same input,
using the port values EasyEffects sends. The difference over two minutes of
the first take:

| stage | RMS difference | worst sample |
|---|---|---|
| expander | -147 dBFS | -95 dBFS |
| EQ | -104 dBFS | -80 dBFS |
| compressor | -164 dBFS | -124 dBFS |

That is float rounding. LSP evaluates its biquads in a different order, and
the EQ's low bands magnify the rounding.

**The whole chain against what EasyEffects sent during the meeting:** a
render of the raw take, compared with `scripts/compare-render.sh`.

| stretch | correlation | loudness, copy vs EasyEffects | your voice, copy − EasyEffects (median, p10, p90) | digital silence, copy vs EasyEffects |
|---|---|---|---|---|
| 4:00–6:00 | 0.992 | -17.9 / -17.8 LUFS | -0.1, -1.7, +1.4 dB | 58.1 / 57.6 % |
| 44:00–47:00 | 0.996 | -13.1 / -13.7 LUFS | +0.0, -1.4, +2.1 dB | 87.5 / 87.4 % |

What still differs:

- **Peaks:** the copy is float, so it keeps what goes over full scale (up to
  +9.4 dBFS). EasyEffects' 24-bit recording clips there.
- **Quiet sounds** (raw -72 to -51 dBFS) come out 1–5 dB lower in the copy.
  DeepFilterNet's output differs slightly from EasyEffects' run:
  - it cuts 10 ms frames at different points;
  - EasyEffects' plugin delay moved during the take;
  - PipeWire's resampler isn't ours.
  
  Below the expander's threshold, those differences come out doubled.

#### Live

`scripts/live-check.sh` plays a stretch of the take as a fake mic, runs
`fabrial run` on it, records the "fabrial" mic, and compares that with the
offline render of the same stretch:

| stretch | correlation | loudness, live vs offline | your voice, live − offline (median, p10, p90) | digital silence, live vs offline |
|---|---|---|---|---|
| 4:00–5:00 | 0.998 | -16.7 / -16.6 LUFS | -0.0, -1.1, +1.0 dB | 71.7 / 71.9 % |
| 44:00–45:00 | 0.998 | -13.3 / -13.2 LUFS | -0.0, -1.3, +1.1 dB | 82.5 / 82.6 % |

The differences come from the same causes as above: live, PipeWire
converts the 16 kHz mic to 48 kHz, and DeepFilterNet's 10 ms frames start
at a different point.

### What each stage does

`scripts/stage-report.sh` measures how much each stage changes the level,
10 ms by 10 ms, from a render made with `--taps`. On the two stretches of
the first take:

| stage | on your voice | on quieter sounds | in short |
|---|---|---|---|
| DeepFilterNet | no change | 1–7 dB lower between -72 and -42 dBFS raw; turns 61 % (4:00–6:00) and 88 % (44:00–47:00) of the time into digital silence | does the cleanup |
| expander | no change | no change, wherever any sound is left | does next to nothing: DeepFilterNet already silences what it would lower (see below) |
| EQ | ±1 dB | +0.2 to +0.9 dB | changes the tone, barely the level; to judge by ear |
| compressor | +15 dB | +15 dB | a fixed volume boost: it lowers your voice by more than 1 dB 0.2 % of the time at 4:00–6:00 and 9.8 % at 44:00–47:00, never by more than 6 dB |

Your voice sits mostly between -40 and -20 dBFS, under the compressor's
-20 dB threshold, so the compressor does little more than add its +15 dB
of makeup gain:

- **It clips:** peaks pass full scale in 5.4 % of your voice at 4:00–6:00
  and 28.5 % at 44:00–47:00 (true peaks +6.5 and +9.4 dBTP).
- **It doesn't even out your level:** you were 5.7 dB louder at
  44:00–47:00 than at 4:00–6:00 (-26.8 vs -32.5 LUFS raw), and the output
  is still 4.8 dB louder (-13.1 vs -17.9 LUFS).
- **It raises everything else by 15 dB too:** the clicks and the nearby
  voices that DeepFilterNet lets through.

How much boost the voice needs: on 2026-11-18, with EasyEffects off and no
boost at all, a coworker found the voice "a bit quiet", though less than
they remembered. In Discord's Studio mode, Discord adds no gain control of
its own, so people hear what fabrial sends. Teams' gain control can't be
turned off.

#### The expander as a gate under the voice

The expander is meant as a gentle gate: it should lower anything quieter
than the voice, as a safety net behind DeepFilterNet, and as the only
cleanup when DeepFilterNet is off to save CPU. It matters most for nearby
voices: they are speech, so DeepFilterNet keeps them.

4:00–6:00 and 44:00–47:00 hold almost nothing between the words (-84 dBFS
raw). 51:00–57:00 has nearby voices. In it:

- **Your voice vs the rest, raw:** the quietest quarter of your speech sits
  below -42 to -49 dBFS, the quietest tenth below -56 to -65. Sound at
  least 1 s away from your voice has a median of -67 dBFS, 90 % of it is
  below -56, and the loudest 10 ms reach -40. The two overlap at the
  bottom of your voice.
- **After DeepFilterNet:** 97 % of the time between your words becomes
  digital silence. What's left peaks at -44 dBFS. The expander only lowers
  the average of that time by 1.9 dB, and leaves the loudest unchanged.
- **Without DeepFilterNet** (`v3-no-dfn`): the expander lowers the faint
  sounds a lot (18 dB at -72 to -66 dBFS raw) but the louder ones, the ones
  you can hear, barely or not at all (5 dB at -60 to -54, none above -54).
  The average between your words only drops by 3 dB, and the loudest
  stays at -40 dBFS, then -25 dBFS after the +15 dB.
- **CPU:** without DeepFilterNet, the chain renders at 342× real time,
  against 11× with it.

So the safety net is needed, but its -50 dB threshold and 2:1 ratio miss
the sounds it's there for. A level gate can't catch the nearby voices that
are as loud as the quiet parts of your voice: that needs to know whose
voice it is ([phase 4](roadmap.md#4-voices-nearby)).

#### The edges of your phrases

A gate must never cut the quiet last word of a sentence, nor the first
sound of one. `stage-report.sh` measures both: the windows with sound up to
0.6 s after your voice before a pause of at least 0.5 s, and up to 0.3 s
before it after one.

- **Ends: DeepFilterNet cuts, not the expander.** DeepFilterNet lowers 15 to
  26 % of those windows by more than 6 dB. They are the fading tail of the
  last syllable: about -62 dBFS raw, some 20 dB under your voice, 50 to
  120 ms after it. Removing them makes phrases stop abruptly. Its
  attenuation limit (80 dB, so it may remove them entirely) is the setting
  to look at. The expander, with its 150 ms release, leaves ends alone.
- **Starts: the expander cuts.** In the two clean stretches, the sound just
  before your voice is the start of the word itself, at about -49 dBFS,
  within 50 ms of it. Before a phrase, the expander is closed and takes its
  15 ms attack to open, so it lowers those first 10 to 20 ms by about
  16 dB: the first sound of each phrase loses its edge.

#### Gate settings tried

Only the expander changes; the rest is awpro-v3. "Gaps" is the time at
least 1 s from your voice in 51:00–57:00, after the gate (before it,
after DeepFilterNet: -79.0 dBFS on average). "Cut" is the share of
windows the gate lowers by more than 6 dB, in the three stretches; for
starts, only the two clean ones count, since in 51:00–57:00 the sound
before a phrase is often a breath or a nearby voice.

| variant | starts at | ratio | attack | release | lookahead | gaps: average, loudest (dBFS) | ends cut | starts cut |
|---|---|---|---|---|---|---|---|---|
| awpro-v3 | -50 dB | 2:1 | 15 ms | 150 ms | none | -80.9, -44.7 | 0–9 % | 91–100 % |
| B | -50 dB | 4:1 | 15 ms | 150 ms | none | -82.2, -45.3 | 0–9 % | 91–100 % |
| C | -50 dB | 4:1 | 5 ms | 400 ms | none | -80.7, -44.4 | 0–1 % | 64–93 % |
| D | -45 dB | 4:1 | 5 ms | 400 ms | none | -85.6, -48.5 | 0–3 % | 82–100 % |
| E | -55 dB | 8:1 | 5 ms | 400 ms | none | -80.1, -44.2 | 0 % | 46–71 % |
| D | -45 dB | 4:1 | 5 ms | 400 ms | 5 ms | -85.0, -47.9 | 0–3 % | 36 % |
| **D** | -45 dB | 4:1 | 5 ms | 400 ms | **10 ms** | **-84.5, -47.7** | **0–3 %** | **0–9 %** |
| E | -55 dB | 8:1 | 5 ms | 400 ms | 10 ms | -79.4, -44.2 | 0 % | 0 % |
| F | -45 dB | 3:1 | 5 ms | 400 ms | 10 ms | -82.9, -46.5 | 0–3 % | 0–9 % |
| **F** | -45 dB | **2:1** | 5 ms | 400 ms | 10 ms | -81.2, -45.4 | 0–1 % | 0 % |

- **A long release protects the ends:** the gate stays open through the
  quiet tail of a phrase. It also stays open after a nearby voice, which
  is why C catches less than B.
- **Only a higher threshold catches more nearby voices:** D, at -45 dB,
  lowers the gaps three times more than awpro-v3 and the loudest leak by
  3 dB. Your voice and its quiet parts are not lowered at any level: they
  come right after louder speech, while the gate is still open.
- **Lookahead protects the starts:** the gate sees 10 ms ahead, so it is
  open when the word starts. It adds 10 ms of delay.
- **Without DeepFilterNet,** D with 10 ms of lookahead lowers the gaps
  from -71.7 to -76.9 dBFS on average, against -74.7 for awpro-v3, cuts no
  ends and no starts. It lowers faint noise, but the nearby voices stay:
  the loudest is still at -40 dBFS.

**By ear** (blind, awpro-v3 against D with 10 ms of lookahead, on
2026-11-19): the nearby voices sounded about the same. On phrase ends,
awpro-v3 may have cut more smoothly. A 4:1 ratio closes three times faster
than 2:1 once the voice stops, which can sound harder. The first excerpt
couldn't be judged: the voice already cuts in the raw mic there (see
[the take](takes/2026-11-17-meeting.md)).

**Kept, in `chains/awpro-v4.toml`:** F at 2:1. It is as gentle as
awpro-v3 and catches about as much, cuts neither ends nor starts, and adds
10 ms of delay. D's extra catch wasn't audible.

#### Volume: an even voice, without clipping

awpro-v3's compressor starts at -20 dB, above most of your voice, so it
acts as a fixed +15 dB, and nothing stops the peaks (see above). The goal:
your quiet phrases as loud as today, your loud ones brought down, nothing
over full scale.

**How it was tried:** DeepFilterNet, the gate and the EQ of awpro-v4 ran
once over the whole take (57 minutes, 88 s of your voice). Each compressor
then ran on that, followed by a limiter at -1 dBFS, with the makeup that
brings the voice to about -18 LUFS. The "spread" is how far apart your
quiet and loud moments are: the level of the 400 ms blocks where you talk,
loud (p90) minus quiet (p10), from `stage-report.sh`'s "How even your voice
is". Raw, it is 12.1 dB. The loudness range (LRA) isn't used: it counts
the nearby voices too, so where you talk little, it measures the office.

| compressor | makeup | quiet / loud phrases (dBFS) | spread | true peak | limiter: voice lowered > 1 dB, > 3 dB, at most |
|---|---|---|---|---|---|
| awpro-v3: -20 dB, 4:1, no limiter | +15 | -21.4 / -10.1 | 11.3 dB | +10.9 dBTP | |
| awpro-v3's, less makeup | +12.2 | -24.2 / -14.7 | 9.4 dB | -0.8 dBTP | 12.1 %, 3.5 %, 8.0 dB |
| -30 dB, 2:1, 10 ms attack | +14.9 | -21.9 / -15.0 | 7.0 dB | -0.8 dBTP | 11.4 %, 2.6 %, 8.8 dB |
| -30 dB, 3:1, 10 ms attack | +15.6 | -21.2 / -15.0 | 6.2 dB | -0.8 dBTP | 11.2 %, 2.1 %, 8.8 dB |
| -30 dB, 3:1, 5 ms attack | +15.6 | -21.2 / -15.1 | 6.2 dB | -0.8 dBTP | 9.7 %, 1.5 %, 7.5 dB |
| -35 dB, 3:1, 10 ms attack | +18.4 | -20.0 / -15.3 | 4.7 dB | -0.8 dBTP | 12.1 %, 2.3 %, 9.3 dB |
| **-30 dB, 3:1, 5 ms, 10 ms lookahead** | **+16** | **-20.9 / -14.9** | **6.0 dB** | **-0.8 dBTP** | **5.1 %, 0.1 %, 3.7 dB** |

(Release 150 ms, 250 ms at 2:1.)

- **Less boost alone isn't enough:** with awpro-v3's compressor, the
  limiter does the evening out, and your quiet phrases come out 3 dB
  quieter than today.
- **A threshold inside your voice evens it out:** at -30 dB, 3:1, your
  quiet phrases keep today's level and the loud ones come down 5 dB. At
  -35 dB it evens out more, but lowers your typical moment by 4 dB instead
  of 1.5, and needs +18 dB of makeup.
- **The makeup stays about the same:** your voice is quiet (-29 LUFS raw),
  so reaching -18 LUFS takes +16 dB, as the loud phrases are first brought
  down. What the gate lets through between your words comes out as loud as
  with awpro-v3 (loudest 10 ms: -28 dBFS, against -29), and that is little:
  99.6 % of that time is digital silence.
- **Lookahead spares the limiter:** the compressor sees 10 ms ahead, so it
  is already down when a loud syllable starts. It adds 10 ms of delay
  (awpro-v4: 41.5 ms in all, awpro-v3: 20 ms), and no measurable CPU.
- **Your quiet minutes and the busy office:** -19.1 and -18.2 LUFS (4:00–6:00
  and 42:00–56:00), against -17.7 and -14.0 with awpro-v3.

The final chain on the three stretches:

| stretch | awpro-v3: LUFS, true peak, voice over full scale, spread | awpro-v4 |
|---|---|---|
| 4:00–6:00 | -17.9, +6.5 dBTP, 5.4 %, 8.0 dB | -19.3, -1.0 dBTP, 0 %, 5.9 dB |
| 44:00–47:00 | -13.1, +9.4 dBTP, 28.5 %, 9.5 dB | -17.2, -0.8 dBTP, 0 %, 3.8 dB |
| 51:00–57:00 | -15.6, +10.9 dBTP, 15.0 %, 10.0 dB | -19.5, -0.9 dBTP, 0 %, 5.7 dB |

**By ear** (blind, awpro-v3 against awpro-v4 at matched loudness, on
2026-11-27, a quiet moment of yours then the busy office): awpro-v4 is
"way better".

**Kept, in `chains/awpro-v4.toml`:** -30 dB, 3:1, 5 ms attack, 150 ms
release, 10 ms lookahead, +16 dB, then the limiter at -1 dBFS. The makeup
is the volume knob: the right level is for a real call to judge.

#### The EQ: tidied, same tone

- **Your voice's low end** (raw, 4:00–6:00 and 44:00–47:00): strongest at
  100–125 Hz, its base; 6–9 dB weaker at 80 Hz. Between your words,
  everything under 100 Hz sits at -87 to -100 dB, and in the whole take the
  loudest moment under 70 Hz is -42.9 dB, 28 dB under the word it belongs
  to. The headset already keeps rumble and thumps out.
- **What awpro-v3's EQ does**, measured with tones through it: the 90 Hz
  shelf against the 50 Hz high-pass gives +1.5 to +2.6 dB at 50–80 Hz,
  under your voice, where only thumps would be; the 9 kHz shelf adds
  +0.6 dB at 7.5–8 kHz.

| Hz | 40 | 50 | 63 | 80 | 100 | 125 | 160 | 500 | 3500 | 8000 |
|---|---|---|---|---|---|---|---|---|---|---|
| awpro-v3's EQ | -0.9 | +1.5 | +2.6 | +2.3 | +1.4 | +0.5 | 0.0 | -1.2 | +2.9 | +0.7 |
| 80 Hz high-pass first, no 50 Hz high-pass or 9 kHz shelf | -8.6 | -4.8 | -1.4 | +0.6 | +1.0 | +0.7 | +0.3 | -1.1 | +3.0 | +0.2 |
| the same without the 90 Hz shelf | -11.6 | -7.8 | -4.2 | -1.4 | -0.1 | +0.3 | +0.3 | -1.0 | +3.0 | +0.2 |

**Kept, in `chains/awpro-v4.toml`:** the second line. Your voice's range
stays within 0.5 dB, and on the three stretches the loudness, evenness,
peaks and gate are within 0.3 dB of before, so there was nothing to judge
by ear. The high-pass now comes first, so a thump can't open the gate.
The 90 Hz shelf, awpro-v3's warmth, stays: removing it is a matter of
taste (1–2 dB at 80–100 Hz).

#### A de-esser: not needed

A de-esser tames harsh "s" sounds (4–8 kHz). In your voice they come out of
awpro-v4 1–2 dB closer to your typical level than in the raw mic, and the
loudest ones not at all; within each "s", the balance doesn't change
(-0.2 dB). So none was added; it comes back if you hear harsh "s" sounds.

Known problems (from the [first take](takes/2026-11-17-meeting.md)):

- **No limiter after +15 dB of makeup gain:** the output clips. Fixed in
  awpro-v4 (see [volume](#volume-an-even-voice-without-clipping)).
- **The 9 kHz high shelf does nothing:** the headset sends 16 kHz audio, so
  nothing above 8 kHz exists. Removed in awpro-v4.
- **The 90 Hz low shelf works against the 50 Hz high-pass:** it boosts what the
  high-pass should remove. Fixed in awpro-v4 (see
  [the EQ](#the-eq-tidied-same-tone)).
- **The high-pass comes after the expander:** low rumble reaches the expander's
  detector. In awpro-v4 it comes first.
- **DeepFilterNet3 runs at 48 kHz:** PipeWire upsamples the 16 kHz mic, so most
  of the model's work goes to empty frequencies.
- **The 425 Hz cut is deeper than set:** -2.5 dB, because of LSP's
  Butterworth-style bell.

## The "radio voice" chain

From a short video, which was an ad for an app called Patch
(<https://vm.tiktok.com/ZN8aLoMQ8/>). It is the classic broadcast chain, in this
order:

1. **High-pass at about 100 Hz:** below it there is almost no voice, only
   rumble.
2. **Downward expander:** lowers the quiet parts between words (fan, keyboard,
   breathing). It must come before the compressor, or the compressor raises
   them again.
3. **De-esser:** lowers the hiss of S sounds. On a 16 kHz mic the hiss sits
   between 4 and 8 kHz.
4. **EQ boost around 3.5 kHz:** the range that makes words clear.
5. **Compressor:** narrows the gap between quiet and loud words.
6. **Limiter:** a ceiling for laughs and shouts, so they don't distort.

## Differences, and the target for the first native chain

awpro-v3 compared with the radio chain:

- **Extra in v3:** a denoiser.
- **Missing from v3:** the de-esser and the limiter.
- **High-pass:** too low in v3, partly cancelled by the shelf, and placed after
  the expander.

Planned first native chain:

| # | stage | settings |
|---|---|---|
| 1 | high-pass | ~80–100 Hz |
| 2 | denoiser | DeepFilterNet3 first, then the [model candidates](research.md) |
| 3 | expander | as in v3 |
| 4 | de-esser | 4–8 kHz |
| 5 | EQ | without the 9 kHz shelf or the 90 Hz boost |
| 6 | compressor | makeup gain tuned to about -16 LUFS |
| 7 | limiter | -1 dBFS ceiling |

Every change is checked on the same recorded takes.
