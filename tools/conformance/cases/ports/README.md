# PAL A500 game ports and keyboard

Run the [28 synthetic reset programs](../../roms/ports.txt) on a 68000
with OCS, 512 KiB Chip RAM and no expansion. The baseline lacked register
selects for JOYTEST and POTGO. The board tests reproduce those accesses
without firmware. No private inputs or real keyboard events are required.

## Reproduce

Use the [pinned Unix builder](../../references/README.md). Set `ARCHIVE` to the verified FS-UAE 3.2.35 source tarball.

```sh
cargo test --locked -p rumiga-core --lib --test ports --test cia_lines
cargo test --locked --test cia --test joy --test pot --test inputs
cargo test --locked --example uae
cargo xtask compare ports
cargo xtask compare ports --archive "$ARCHIVE"
cargo xtask compare ports --polled-keyboard
cargo xtask compare ports --polled-keyboard --archive "$ARCHIVE"
```

The live commands exit 1 on a primary mismatch, including the keyboard
startup differences below. They compare the full dispatch stream through
the first terminal branch, then independently compare every absolute
MOVE.B/W result by instruction PC and operand width on the following
dispatch. They check the [frozen WinUAE windows](windows.txt) using the
[shared CPU encoding](../copper/README.md#observations). The offline test
checks 26 full windows for the wire model. For the other two it checks
the common prefix and separate protocol assertions. A second test
requires all 28 windows to match for the polled source.

Each line has a name, input kind, X, Y, button mask and original 68000
words starting at $FC0008. `*N` repeats N NOPs. The harness appends BRA.S
to itself. Motion units are completed quadrature transitions. For the
stick, X bits 0 through 3 are left, right, up and down in that order.
Button bits 0 and 1 press fire and the second button.

The existing reference replay applies controller events at field 1.
Rumiga queues edges 16 ticks apart from tick 564784 during the NOP span.
Reads follow the last edge. This checks settled levels and contact order,
not the absolute timing of host events. The secondary `floating` run
disconnects both port-zero pull-ups at tick 33 for every program. Neither
reference nor the primary verdict changes.

The `keys` case queues raw Amiga $20 and $A0 before the guest acknowledges
startup. The reference hook calls `record_key_direct` with rotated codes
at the first keyboard poll. It never writes SDR or IRQ state. All other
reference runs check that the dormant hook leaves the complete trace
unchanged. For `keys` the two runs both use the hook and must repeat exactly.

| Local binary | SHA-256 |
| --- | --- |
| WinUAE 877cde8b | `15c5d37b073c706e590fbe561d73d976da67f150ba0b0a1e5c685d5a38b4d37b` |
| WinUAE with keyboard input | `918609eae44acfc7884f418649558f3588157fd6cb960677f04238753dae54a4` |
| FS-UAE 3.2.35 | `652012c3439828c7a4603938a2c459c92392dbb805b5dde133db22af7df46cb3` |
| FS-UAE with keyboard input | `468cadd22067158f777ce325652b4b0b42af9dae654b687041ae38d24398e9db` |

## Observations

| Reference and keyboard | Full CPU windows | All reads | All reads with floating P5/P9 |
| --- | ---: | ---: | ---: |
| WinUAE, wire | 26/28 | 26/28 | 8/28 |
| WinUAE, polled | 28/28 | 28/28 | 10/28 |
| FS-UAE, wire | 0/28 | 7/28 | 24/28 |
| FS-UAE, polled | 0/28 | 9/28 | 26/28 |

With the wire source, 148 of 150 individual reads at the same guest
PCs agree with WinUAE and 128 with FS-UAE. Disconnecting the pull-ups yields 130 and 146 respectively.
These counts include matching reads inside programs with other differences.

With the wire source, WinUAE first differs in `serialirq` at tick 27312. PORTS is set in
WinUAE and clear in Rumiga. In `noack` the first visible difference is
at tick 72264 when D1 contains $08 in WinUAE and $00 in Rumiga.
FS-UAE already differs at the first post-reset dispatch. In `keys`
it has VERTB at tick 48. In `reset` the first MOVE completes at tick
96 instead of 104. All 11 reads in `keys` agree with both references,
including SDR values $00, $04, $02, $BF and $BE.

With `--polled-keyboard`, all 669,911 dispatches and 150 individual
reads match WinUAE, including the first PORTS assertion in `serialirq`.
130 reads agree with FS-UAE. CPU differences remain visible. Both modes
receive the same raw key events. See the [clock contract](../../../../specs/001-machine/contracts/bus.md#pal-a500-game-ports-and-keyboard)
for polling, timeout and interrupt synchronization. The board tests
also check restore during a handshake and service during sync hold.

Source inspection of `cia.cpp` shows that `check_keyboard` in both
references presents the entire startup byte at a keyboard poll. The wire model
uses [Appendix G bit order and handshake](https://amigadev.elowar.com/read/ADCD_2.1/Hardware_Manual_guide/node0173.html),
[power-up](https://www.amigadev.elowar.com/read/ADCD_2.1/Hardware_Manual_guide/node0177.html)
and [resynchronization](https://amigadev.elowar.com/read/ADCD_2.1/Hardware_Manual_guide/node0176.html).
It clocks one logical one per attempt. An unacknowledged edge repeats
after 143 ms. With no intervening handshake, eight edges are needed to
fill SDR. The model starts the first bit immediately, uses nominal
20 µs thirds and accepts a 1 µs handshake. Software should allow 85 µs.
A missed byte triggers $F9 and retransmission after resynchronization.
No physical timing measurement was made. MCU self-test duration, keys
held through power-on and reset chords remain outside this model.

### A500 keyboard MCU

The [MCU observer](../../examples/uae/workloads.rs) selects
`keyboard_type=a500_6570-036` and passes a private copy of the input as
`keyboard_rom_file`. Use the same verified WinUAE checkout as above or
the [98487502 builder](../sync/README.md#winuae-controls). The public
test needs neither Kickstart nor a keyboard dump.

```sh
cargo test --locked --test cia_lines keyboard_mcu
cargo xtask compare keyboard-mcu
```

The public test runs the existing 68000 `serialirq` program alongside
an original 6500/1 program. The sender clocks $04, waits for KDAT to
go low and high, then clocks $02. These are encoded power-up bytes.
The sender has no keyboard scanner, self-test or timeout recovery.
It exercises the MCU input path without reproducing the original firmware.

The runner requires a successful load of the selected path, A500 mode,
KCLK activity and identical CPU recordings before and after instrumentation.
The [window](keyboard-mcu.txt) contains decimal ticks and hexadecimal values.
`edge` is a KCLK transition with KCLK in bit 1 and KDAT in bit 0. Preserve
row order at equal ticks. `ack` records the host handshake, `sdr` the
completed byte, `irq` CIA-A assertion and `ext` PORTS delivery.

| Byte | SDR | CIA-A IRQ | PORTS |
| --- | ---: | ---: | ---: |
| $04 | 13368 | 13424 | 13432 |
| $02 | 47872 | 47944 | 47952 |

Both WinUAE builds agree on all 40 rows. The guest reads ICR $88 twice.
The [receiver test](../../../../crates/rumiga-core/tests/cia_lines.rs)
uses only the clock, data and handshake inputs. It enables level 2 and
rearms PORTS between pulses to observe each delivery independently.
Moving the first clock pulse ahead of handshake release at tick 36264
loses one bit and prevents the second interrupt.

WinUAE [WriteCIAA](https://github.com/tonioni/WinUAE/blob/984875027c38d332261809b58fafce53306f1a61/cia.cpp)
updates CRA before running the MCU on a direction change. Its
[6500/1 implementation](https://github.com/tonioni/WinUAE/blob/984875027c38d332261809b58fafce53306f1a61/kbmcu/keyboard_mcu_6500_1.cpp)
collects eight rising edges inside `get_kbit` and calls `cia_keyreq`
with a complete byte. Several writes can occur in one MCU service.
These timestamps establish emulator event ordering only. They cannot
establish physical pulse widths or CIA timer behavior at individual edges.

#### Workbench entry control

Set the two [Workbench media variables](../README.md#workbench-13d).
Both commands compare the standard Rumiga wire source through marker 89.
They return a nonzero status on a CPU difference. The first uses the
test sender with a leading zero and an additional handshake. The second
requires the private 2048-byte [ROM id 321](https://github.com/tonioni/WinUAE/blob/984875027c38d332261809b58fafce53306f1a61/rommgr.cpp)
and verifies its SHA-1 before launching. Missing private media mean
SKIP in discovery. Explicitly selecting a missing or wrong ROM fails.

```sh
cargo xtask compare keyboard-mcu --synthetic-workbench
cargo xtask compare keyboard-mcu --workbench-rom "$KEYBOARD_ROM"
```

With the synthetic sender both builds release the handshake at 48780864.
The first unequal dispatch follows 1,283,846 starts. At 48792712 both
dispatch $FC1722 with INTREQ $1048 in WinUAE and $1040 in Rumiga.
The next PC difference follows $FC1724. WinUAE enters $FC0CE2 at
48793048. Rumiga proceeds to $FC1728 at 48792872.

| Source of $04 | SDR | CIA-A IRQ | PORTS | Handler |
| --- | ---: | ---: | ---: | ---: |
| WinUAE synthetic MCU | 48792648 | 48792704 | 48792712 | 48793048 |
| Rumiga wire before CIA-013 | 48793917 | 48793984 | 48793992 | 48794216 |
| Rumiga wire | 48794064 | 48794064 | 48794072 | 48794304 |

The handler of the last row was measured without a disk. Its SDR, IRQ and
PORTS ticks follow from the unchanged last clock at 48793917. The first
unequal dispatch and its start count are the same before and after.

A separate isolated wiring experiment replayed the 48 synthetic `edge`
rows into CIA-A instead of clocking the built-in keyboard. For a batch
on handshake release, apply the edges after the actual guest CRA write.
No SDR, IRQ or CPU state was supplied. With 98487502 the common prefix
then reached 1,293,703 starts. The first difference was SR at $FE8F96
at 49343824 in field 87, the [TOD polling case](../sync/README.md#byte-polling-control).
Applying the batch before CRA instead retained the field 86 difference.
This experiment is excluded from stock verdicts. The original 6570-036
firmware and a physical keyboard were not measured.

### CIA-B serial photographs

On the A500 board CIA-B PA0 and PA1 are wired to its own SP and CNT pins.
Six [vAmigaTS `ser` programs](https://github.com/dirkwhoffmann/vAmigaTS/tree/119af0adc097a93ce5b6d3bfd30f72efd44f0fa8/CIA/CIA/ser)
use this to clock bits into SDR with port writes, all interrupts masked.
Each has a photograph of an A500 with ECS. Eight upper bars show ICR, eight
lower ones SDR, MSB first. Set `SER` to that revision's `CIA/CIA/ser`.

```sh
cargo xtask compare serial --disks "$SER" --candidate-only
cargo xtask compare serial --disks "$SER"
```

The first command samples x 360, every eighth line from VPOS 52 and 132,
in fields 200 to 260. All 61 words must equal the photograph. `ser3` clocks
one bit per field, so one field in eight completes a byte and may show its
cause. The photograph does not decide that field. The second command
also compares each field with WinUAE. `ser5` is excluded because its
published photograph is byte-identical to that of `ser3`.

| Program | Photo | Before | Rumiga | WinUAE 877cde8b |
| --- | --- | --- | --- | --- |
| ser1, ser4: eight clocks, then read ICR and SDR | 00A5 | 0000 | 00A5 | 08A5 |
| ser2: raise SP and CNT in one write | 084B | 0000 | 084B | 084B |
| ser3: one clock per field | 00AA | 0000 | 00AA, every eighth field 08AA | 00AA, every eighth field 08AA |
| ser6: reverse the port right after the fourth clock | 088F | 008F | 088F | 085A |
| ser7: as ser6 with a pause before the reversal | 085A | 008F | 085A | 085A |

In `ser1` the 68000 reads ICR three E periods after the last clock and SDR
after six. The cause is still clear and the byte has arrived. In `ser6` a
byte completes with the fourth clock because every reversal restarts the
count in mid field. The CRA write three E periods later keeps the old SDR
but does not stop the interrupt. Both cases rule out a cause or a byte that
becomes visible with the CNT edge. The model delivers both four E data
edges after the port write, the earliest edge that fits. vAmiga 329c1e9b
`CIASerInt0` and `CIASsrToSdr0` also use a fixed pipeline without regard
to the mask.

The photographs do not separate output delay at PA from latency behind
CNT. They show no enabled interrupt and no CIA-A. Using the same path for
the keyboard is therefore an inference. It raises the two [MCU](#a500-keyboard-mcu)
interrupts 80 ticks after WinUAE. See CIA-013 and CIA-014.

### CIA serial and interrupt boundaries

The [timer input modes](https://www.amigascene.nl/AmigaDevDocs/Hardware_Manual/Hardware_Manual_guide/node0139.html),
[SDR output](https://www.amigascene.nl/AmigaDevDocs/Hardware_Manual/Hardware_Manual_guide/node0140.html)
and [ICR semantics](https://www.amigascene.nl/AmigaDevDocs/Hardware_Manual/Hardware_Manual_guide/node0142.html)
come from HRM Appendix F. In `cia_lines`, eight positive transitions take
each external timer from 32 to 24 while shifting $FF into SDR. With Timer
A loaded with 3, five pulses and only its interrupt enabled, expect ICR
$81, INTREQ $0008 and IPL 2. The CIA tests cover Timer B gating, one-shot
reload and two consecutive output bytes clocking another CIA.

The phase sweep compares an injected byte with eight pulses ending on
the same tick. The injected byte follows the E landmarks of WinUAE
877cde8b `get_cia_sync_cycles` and `CIA_sync_interrupt`. The wire byte
passes two E data edges first and then meets the same landmarks. The
strobe tests check ICR and mask changes around delivery. The restore
test samples SDR, ICR, IRQ and PORTS independently. The [cold run](../sync/README.md#byte-polling-control)
still presents the two bytes at different times. This sweep tests an
implementation contract. Physical sub-E races and electrical contention
between active drivers remain unmeasured.

The two `inputdevice.cpp` implementations differ in `cap_check` and
`handle_joystick_buttons`. At $FC6D68 in `pullup`, FS-UAE reads $0000
and WinUAE reads $0500. A floating connector reproduces the former
without changing code in the chips. This is a sensitivity test, not
evidence of a particular physical device. In `buttonout`, FS-UAE reads
$FD from PRA while WinUAE and Rumiga read $BD. FS-UAE returns the output
latch on PA6 even when the button is grounded. With floating pins the
other wire-mode FS-UAE read differences are `serialirq`, `noack` and `serialout`.
Digital POT thresholds approximate WinUAE. Analog paddles are untested.
