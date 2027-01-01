# PAL A500 game ports and keyboard

Run the [28 synthetic reset programs](../../roms/ports.txt) on a 68000
with OCS, 512 KiB Chip RAM and no expansion. The baseline lacked register
selects for JOYTEST and POTGO. The board tests reproduce those accesses
without firmware. No private inputs or real keyboard events are required.

## Reproduce

Use the [pinned Unix builder](../../references/README.md). Set `REF` to its
checkout and `ARCHIVE` to the verified FS-UAE 3.2.35 source tarball.

```sh
cargo test --locked -p rumiga-core --lib --test ports --test cia_lines
cargo test --locked --test cia --test joy --test pot --test inputs
python3 -IB tools/conformance/references/test_cases.py
python3 -IB tools/conformance/references/ports.py "$REF"
python3 -IB tools/conformance/references/ports.py "$REF" --archive "$ARCHIVE"
python3 -IB tools/conformance/references/ports.py "$REF" --polled-keyboard
python3 -IB tools/conformance/references/ports.py "$REF" --polled-keyboard --archive "$ARCHIVE"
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

### CIA serial and interrupt boundaries

The [timer input modes](https://www.amigascene.nl/AmigaDevDocs/Hardware_Manual/Hardware_Manual_guide/node0139.html),
[SDR output](https://www.amigascene.nl/AmigaDevDocs/Hardware_Manual/Hardware_Manual_guide/node0140.html)
and [ICR semantics](https://www.amigascene.nl/AmigaDevDocs/Hardware_Manual/Hardware_Manual_guide/node0142.html)
come from HRM Appendix F. In `cia_lines`, eight positive transitions take
each external timer from 32 to 24 while shifting $FF into SDR. With Timer
A loaded with 3, five pulses and only its interrupt enabled, expect ICR
$81, INTREQ $0008 and IPL 2. The CIA tests cover Timer B gating, one-shot
reload and two consecutive output bytes clocking another CIA.

The phase sweep compares a completed byte with eight pulses ending on
the same tick. The old wire path asserted IRQ one E period earlier at
residues 9 through 24. Both paths now follow the same E landmarks as
WinUAE 877cde8b `get_cia_sync_cycles` and `CIA_sync_interrupt`. The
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
