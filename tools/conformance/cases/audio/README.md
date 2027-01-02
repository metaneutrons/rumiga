# Paula audio on the PAL A500

The [19 cold programs](../../roms/audio.txt) run on a 68000 with 512 KiB
Chip RAM, no expansion and no display DMA, in the
[Blitter program format](../blitter/README.md). Each row sets up one or
more channels, then polls or waits for the output.

## Reproduce

Use the [pinned Unix build and PAL settings](../../references/README.md).

```sh
cargo test --locked -p rumiga-paula --test audio
cargo test --locked -p rumiga-conformance --test audio
cargo xtask compare audio
```

The offline tests use [frozen WinUAE windows](windows.txt). The live
command returns 1 because of the differences below and cannot update the
fixture. FS-UAE has no audio tap yet.

| Local binary | SHA-256 |
| --- | --- |
| WinUAE 877cde8b | `d74c2cc98156e7ba68961d2c0553ae5d1d2330729e8df763e65afff34bfbf0df` |
| WinUAE 877cde8b with taps | `67f7a3c99c706bcbff4ba58f06b04c7b8f477c3bb97e6f97c9f6421a801527c6` |

| Programs | Observable behavior |
| --- | --- |
| direct, directslow, directedge, ackedge | Output from CPU writes to AUDxDAT, periods, acknowledgement around the end of a word |
| loop, four, one, fast, zero | DMA start, four channels in one line, one-word blocks, minimal and zero period |
| stop, restart, reload | DMACON changes at each state, new location and length at the block end |
| period, volume, both, attach3, directmod | Attached modulation of the next channel, channel 3 without a target |
| contend, blit | CPU and Blitter access around the four audio slots |

## WinUAE observations

Times are in eighths of a CCK. All grants, fetches and DMA output levels
match, as do the time, program counter and status of every CPU dispatch.
Two differences remain, and the offline test applies exactly these shifts:

- Under DMA each interrupt reaches INTREQ 8 ticks before WinUAE.
- Output started by a CPU write to AUDxDAT changes 8 ticks after WinUAE.

CPU data registers differ in six programs where a poll of INTREQ sees the
earlier request. In `direct`, `directedge` and `ackedge` a strobe or an
acknowledgement next to the end of a word then falls on its other side.
From there on the event lists differ, and the test retains the first pair.

## Interrupt photographs

Sixteen [vAmigaTS disks](https://github.com/dirkwhoffmann/vAmigaTS/tree/119af0adc097a93ce5b6d3bfd30f72efd44f0fa8/Paula/Audio/timing)
start channel 0 from the Copper and paint a bar in each audio interrupt
handler. Each has a photograph of an A500 with ECS. Set `AUD` to that
folder and `RUMIGA_MEDIA_A500` to Kickstart 34.005.

```sh
cargo xtask compare audio-photos --disks "$AUD" --candidate-only
cargo xtask compare audio-photos --disks "$AUD"
```

[photos.txt](photos.txt) lists the SHA-256 of each disk and the bars on
lines $58 to $B7 in Hires dots of the raw 752-dot window. These bars are
Rumiga's own output, accepted after measuring it against the photographs.
They are not digitized from them. Each of fields 352 to 354 must repeat
them. The second command also compares WinUAE.

The measurement fits the camera geometry per disk and follows it from line
to line. Bars agree within about ten dots, one CCK being four. The model
alternatives move a bar by at least 20 dots or add and remove whole bars,
so one CCK is decided through its effect on the handler, not directly.
Eleven disks have no contradicting line. In `dmatim1`, `dmatim2` and
`dmatim7` the one flagged line each has its bar at the expected place on
inspection. `dmatim5` has a monitor message over empty lines. The left end
of line $96 in `dmatim4` stays unresolved. Below line $B7 the geometry is
too uncertain.

| Model | Disks that differ from the accepted bars |
| --- | --- |
| Rumiga | none of 16 |
| Request reaches INTREQ without delay | 7: audtim3, audtim4, dmalen0, dmatim1 to dmatim4 |
| Sequencer sees AUDxIR without delay | 3: audtim3, audtim4, dmatim1 |
| Stopping direct output raises an interrupt | 7: audtim1 to audtim5, dmatim1, dmatim3 |
| WinUAE 877cde8b | 10: audtim1 to audtim5, dmalen0, dmatim1 to dmatim4 |

`audtim1` gives the clearest case. At period $12 direct output ends while
its first request is still pending, and the photograph shows no second
handler. WinUAE paints one. At period $13 both do.

Hence AUDxDAT and AUDxIR pass one input register of one CCK, and a request
reaches INTREQ one CCK after its transition. The photographs show
interrupts only. The later start of direct output follows from using one
register for the strobe and is unmeasured. See AUDIO-005 and AUDIO-006.

Output is the digital sample and volume of each channel. Pulse width
modulation and the analog filters have no model or measurement here.
