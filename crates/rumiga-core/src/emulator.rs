// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2025 Fabian Schmieder

//! Main emulation loop tying CPU and chipset together.

#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use m68k::CpuCore;
use m68k::NoOpHleHandler;
use rumiga_platform::TraceSink;

use core::time::Duration;

use crate::digest::StateDigest;

use crate::audio::AudioState;
use crate::blitter::BlitterState;
use crate::chipset::CustomChipState;
use crate::copper::CopperState;
use crate::custom;
use crate::events::{EventScheduler, EventType};
use crate::floppy::FloppyController;
use crate::memory::{AmigaMemory, CpuClock, MemoryConfig};
use crate::network::MacAddress;
use crate::playfield::{self, PlayfieldState};
use crate::sprites::SpriteEngine;
use crate::video::VideoStandard;
use rumiga_platform::{BoundedQueue, OverflowPolicy, QueueAdmission};

use crate::replay::{InputEvent, InputRecorder, InputRecording, ReplayError};

mod dma;
pub(crate) use dma::SpillRaster;
mod scanline;
mod suspend;

pub use crate::state::{MachineState, StateError};
pub use suspend::SuspendedMachine;

/// Display width in pixels.
const DISPLAY_WIDTH: usize = playfield::DISPLAY_WIDTH as usize;

/// Framebuffer size in pixels.
pub(crate) const FRAMEBUFFER_SIZE: usize = DISPLAY_WIDTH * playfield::DISPLAY_HEIGHT as usize;

/// Capacity of the guest keyboard queue.
///
/// The queue drains one event every three frames, so about 17 events per second under
/// PAL. A burst longer than this capacity loses events, which is what the queue's
/// counters exist to make visible.
pub const MAX_KEY_EVENTS: usize = 16;

/// Overflow policy for the guest keyboard queue.
///
/// Refusing the newest event preserves the order of what is already typed, which is what
/// a full keyboard buffer does on real hardware: the keystrokes are lost at the source
/// rather than reordered. This matches the behaviour the previous unnamed bound had, so
/// the policy makes an existing decision explicit rather than changing it.
pub const KEY_EVENT_OVERFLOW: OverflowPolicy = OverflowPolicy::RejectNewest;

/// Number of words dumped per bitplane in scanline capture manifests.
pub const VIDEO_SCANLINE_WORD_DUMP: usize = 48;

/// Number of early active scanlines retained for video capture diagnostics.
pub const EARLY_VIDEO_SCANLINE_DUMP: usize = 24;

/// Video register snapshot from the most recent rendered bitplane scanline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoScanlineSnapshot {
    /// Beam vertical position.
    pub vpos: u16,
    /// Destination framebuffer line.
    pub framebuffer_line: u16,
    /// Display window horizontal start.
    pub hstart: u16,
    /// Display window horizontal stop.
    pub hstop: u16,
    /// Display window vertical start.
    pub vstart: u16,
    /// Display window vertical stop.
    pub vstop: u16,
    /// Bitplane control register 0.
    pub bplcon0: u16,
    /// Bitplane control register 1.
    pub bplcon1: u16,
    /// Display data fetch start.
    pub ddfstrt: u16,
    /// Display data fetch stop.
    pub ddfstop: u16,
    /// Odd bitplane modulo.
    pub bpl1mod: u16,
    /// Even bitplane modulo.
    pub bpl2mod: u16,
    /// Address of the first word fetched on this line for each active plane.
    pub bplpt: [u32; playfield::MAX_PLANES],
    /// Words actually fetched per plane, padded with zeroes.
    pub bitplane_words: [[u16; VIDEO_SCANLINE_WORD_DUMP]; playfield::MAX_PLANES],
    /// Active plane count.
    pub num_planes: usize,
}

/// Helper to translate raw Amiga keycodes to the required CIA-A SDR register format.
/// The Amiga ROM keyboard handler decodes SDR via: decoded = ror( ~SDR, 1 )
/// Therefore, the required SDR value is: SDR = ~( rol( decoded, 1 ) )
const fn translate_amiga_keycode(keycode: u8) -> u8 {
    !keycode.rotate_left(1)
}

#[derive(Clone, Copy)]
struct ShownField {
    raster: VideoStandard,
    long: bool,
    /// The field before had the other length.
    interlaced: bool,
}

/// Main emulator state combining CPU and all chipset subsystems.
pub struct Emulator {
    /// m68k CPU core.
    pub cpu: CpuCore,
    /// Amiga memory subsystem.
    pub memory: AmigaMemory,
    /// Custom chip register state.
    pub chipset: CustomChipState,
    /// Experimental scheduler. The scanline loop does not advance it yet.
    pub events: EventScheduler,
    /// Copper coprocessor.
    pub copper: CopperState,
    /// Bitplane/playfield renderer.
    pub playfield: PlayfieldState,
    /// Blitter DMA engine.
    pub blitter: BlitterState,
    /// Floppy disk controller.
    pub floppy: FloppyController,
    /// Audio subsystem.
    pub audio: AudioState,
    /// Sprite engine.
    pub sprites: SpriteEngine,
    /// RGB565 framebuffer, sized for the taller of the two video standards.
    ///
    /// PAL is taller than NTSC, so this buffer holds either. Under NTSC the
    /// lines beyond the active height are never written.
    pub framebuffer: Vec<u16>,
    /// Frames completed since construction.
    ///
    /// This is the replay clock. It lives in the machine rather than in a shell so
    /// that a recording's frame indices mean the same thing to every caller.
    frames_run: u64,
    /// Optional recorder capturing input as it is delivered.
    input_recorder: Option<InputRecorder>,
    /// Optional recording being replayed, with the index of the next event to apply.
    replay: Option<(InputRecording, usize)>,
    /// Pending guest register writes drained from the memory log.
    ///
    /// Retained for the same reason as `copper_writes`. This one is the larger cost: a
    /// booting guest writes custom registers on nearly every scanline, so the previous
    /// `collect()` allocated roughly once per scanline, which a one-minute measurement
    /// showed as 978,521 allocations.
    guest_reg_writes: Vec<(u16, u16)>,
    /// Palette writes retained until the beam reaches their horizontal position.
    copper_writes: Vec<playfield::PaletteWrite>,
    /// Optional injected sink for instruction tracing.
    trace_sink: Option<Box<dyn TraceSink + Send>>,
    /// Optional trace limit (number of instructions).
    trace_limit: Option<u64>,
    /// Count of traced instructions.
    trace_count: u64,
    /// Whether a complete frame has been rendered.
    pub frame_ready: bool,
    /// Field that the framebuffer shows. Unknown after a restore.
    shown_field: Option<ShownField>,
    /// Elapsed raster time in base clocks (two per colour clock), including idle time.
    pub total_cycles: u64,
    // Instructions retire atomically and can cross a scanline boundary.
    cpu_lead: u32,
    // A stock 68EC020 can retire halfway through a raster base clock.
    cpu_clock: CpuClock,
    /// First scanline in the current frame that rendered active bitplanes.
    pub first_video_scanline: Option<VideoScanlineSnapshot>,
    /// First active bitplane scanlines in the current frame.
    pub early_video_scanlines: Vec<VideoScanlineSnapshot>,
    /// Most recent scanline that rendered active bitplanes.
    pub last_video_scanline: Option<VideoScanlineSnapshot>,
    /// Pending keyboard events (keycode, pressed).
    key_events: BoundedQueue<(u8, bool)>,
    /// Mouse delta X accumulator.
    mouse_dx: i16,
    /// Mouse delta Y accumulator.
    mouse_dy: i16,
    /// Mouse button state (left pressed).
    mouse_left: bool,
    /// Mouse button state (right pressed).
    mouse_right: bool,
    /// Mouse X hardware quadrature counter.
    mouse_x_counter: u8,
    /// Mouse Y hardware quadrature counter.
    mouse_y_counter: u8,
}

/// Raster registers at the field edge, before a crossing instruction retires.
#[derive(Clone, Copy, Debug)]
pub struct FieldBoundary {
    /// Interrupt enables at the last bus strobe before VSYNC.
    pub intena: u16,
    /// Interrupt requests latched at the edge.
    pub intreq: u16,
    /// DMA channel enables.
    pub dmacon: u16,
    /// Copper list bases.
    pub lists: [u32; 2],
    /// Copper instruction address before restart.
    pub copper_pc: u32,
}

impl Emulator {
    /// Update the dynamic disk status byte read by the CPU from CIA-A PRA.
    pub fn update_disk_status(&mut self) {
        self.split_bus().1.update_disk_status();
    }

    /// Create a new emulator with the given memory configuration.
    ///
    /// Schedules the initial `HSync` event.
    #[must_use]
    pub fn new(config: MemoryConfig) -> Self {
        let mut events = EventScheduler::new();
        events.schedule(EventType::HSync, crate::events::CYCLES_PER_SCANLINE);

        let cpu_type = config.cpu_type;
        let mut chipset = CustomChipState::new(config.video_standard);
        let floppy = FloppyController::for_standard(config.video_standard);
        chipset.aga = config.aga;
        let mut playfield = PlayfieldState::new();
        if chipset.aga {
            // FS-UAE 3.2.35 custom_reset selects COLOR08 for AGA PF2.
            playfield.bplcon3 = 0x0c00;
        }
        let mut memory = AmigaMemory::new(config);
        let mut cpu = CpuCore::new();
        cpu.set_cpu_type(cpu_type);
        // The CPU crate defaults both 020 variants to a full bus.
        // Only A23..A0 leave the EC020. Logical registers stay 32-bit.
        if cpu_type == m68k::CpuType::M68EC020 {
            cpu.address_mask = crate::memory::EC020_ADDRESS_MASK;
        }
        // The stock A1200 has no external 68881/68882. Building the
        // desktop with floating-point support must not populate the socket.
        if memory.stock_020() {
            cpu.fpu_present = false;
        }
        cpu.reset(&mut memory);

        Self {
            cpu,
            memory,
            chipset,
            events,
            copper: CopperState {
                state: crate::copper::CopperExecState::Restart,
                ..CopperState::new()
            },
            playfield,
            blitter: BlitterState::new(),
            floppy,
            audio: AudioState::new(),
            sprites: SpriteEngine::new(),
            framebuffer: vec![0; FRAMEBUFFER_SIZE],
            frames_run: 0,
            input_recorder: None,
            replay: None,
            guest_reg_writes: Vec::new(),
            copper_writes: Vec::new(),
            trace_sink: None,
            trace_limit: None,
            trace_count: 0,
            frame_ready: false,
            shown_field: None,
            total_cycles: 0,
            cpu_lead: 0,
            cpu_clock: CpuClock::default(),
            first_video_scanline: None,
            early_video_scanlines: Vec::new(),
            last_video_scanline: None,
            key_events: BoundedQueue::new(MAX_KEY_EVENTS, KEY_EVENT_OVERFLOW),
            mouse_dx: 0,
            mouse_dy: 0,
            mouse_left: false,
            mouse_right: false,
            mouse_x_counter: 0,
            mouse_y_counter: 0,
        }
    }

    /// Load Kickstart ROM data into memory.
    ///
    /// Re-resets the CPU so it picks up the correct reset vectors from the new ROM.
    pub fn load_rom(&mut self, data: &[u8]) {
        self.memory.load_rom(data);
        self.cpu.reset(&mut self.memory);
        // FS-UAE 3.2.35 m68k_reset2 clears XNZVC on every model.
        // The CPU library defaults to Z set, independent of bus timing.
        self.cpu.set_ccr(0);
        self.cpu_clock = self.memory.reset_clock(&mut self.cpu);
        if self.memory.timed_cpu_bus() {
            // The timed 68000 has both IR and IRC loaded at dispatch.
            self.cpu.full_prefetch(&mut self.memory);
        }
    }

    /// Enable an A2065-compatible Zorro II Ethernet card.
    pub fn enable_a2065(&mut self, mac_address: MacAddress) {
        self.memory.enable_a2065(mac_address);
    }

    /// Disable the emulated A2065-compatible Zorro II Ethernet card.
    pub fn disable_a2065(&mut self) {
        self.memory.disable_a2065();
    }

    /// Mount media already present at power-on. For runtime changes use
    /// [`Self::insert_floppy`], which leaves /CHNG asserted until a step.
    pub fn mount_boot_floppy(&mut self, drive: usize, data: Vec<u8>) {
        self.floppy.insert_disk(drive, data);
        if let Some(disk) = self.floppy.drives.get_mut(drive) {
            disk.disk_changed = false;
            self.update_disk_status();
        }
    }

    /// Insert an ADF disk image into the specified floppy drive (0–3).
    pub fn insert_floppy(&mut self, drive: usize, data: Vec<u8>) {
        self.floppy.insert_disk(drive, data);
        if self.floppy.any_drive_selected() {
            self.update_disk_status();
        }
    }

    /// Detach the mounted image without copying. The host must handle any
    /// dirty data before discarding the returned buffer.
    #[must_use]
    pub fn eject_floppy(&mut self, drive: usize) -> Option<Vec<u8>> {
        let image = self.floppy.eject_disk(drive)?;
        self.update_disk_status();
        Some(image)
    }

    /// Returns whether the specified floppy drive (0–3) has dirty data.
    #[must_use]
    pub fn floppy_dirty(&self, drive: usize) -> bool {
        self.floppy.drives.get(drive).is_some_and(|d| d.dirty)
    }

    /// Clears the dirty flag on the specified floppy drive (0–3).
    pub fn clear_floppy_dirty(&mut self, drive: usize) {
        if let Some(d) = self.floppy.drives.get_mut(drive) {
            d.dirty = false;
        }
    }

    /// Extract the ADF disk image data from the specified floppy drive (0–3).
    #[must_use]
    pub fn extract_floppy(&self, drive: usize) -> Option<Vec<u8>> {
        self.floppy.drives.get(drive).and_then(|d| d.data.clone())
    }

    /// Insert a Virtual hardfile (.hdf) disk image into the Gayle IDE controller.
    pub fn insert_hdf(&mut self, data: Vec<u8>) {
        self.memory.ide.borrow_mut().insert_disk(data);
    }

    /// Check if the in-memory hardfile buffer is dirty.
    #[must_use]
    pub fn hdf_dirty(&self) -> bool {
        self.memory.ide.borrow().hdf_dirty
    }

    /// Reset the dirty flag of the hardfile buffer.
    pub fn clear_hdf_dirty(&mut self) {
        self.memory.ide.borrow_mut().hdf_dirty = false;
    }

    /// Extract the current hardfile byte vector from the IDE controller.
    #[must_use]
    pub fn extract_hdf(&self) -> Option<Vec<u8>> {
        self.memory.ide.borrow().disk_data.clone()
    }

    /// Set the floppy speed percentage. `0` selects turbo mode.
    pub fn set_floppy_speed_percent(&mut self, percent: u16) -> bool {
        self.floppy.set_speed_percent(percent)
    }

    /// Queue a keyboard event for CIA handling.
    ///
    /// Returns what the overflow policy did with the event. A full queue refuses the
    /// event and counts it; a caller that ignores the result gets the previous
    /// behaviour, but the loss is now recorded rather than invisible.
    pub fn key_event(&mut self, keycode: u8, pressed: bool) -> QueueAdmission {
        if let Some(recorder) = self.input_recorder.as_mut() {
            recorder.key(self.frames_run, keycode, pressed);
        }
        self.apply_key_event(keycode, pressed)
    }

    /// Apply a key event without recording it.
    ///
    /// Replay goes through here rather than reimplementing the effect. A second
    /// implementation drifts: the first version of this replay path updated the
    /// mouse deltas but not the mouse counters, and the determinism test caught it.
    fn apply_key_event(&mut self, keycode: u8, pressed: bool) -> QueueAdmission {
        self.key_events.push((keycode, pressed))
    }

    /// Key events currently queued for the guest.
    #[must_use]
    pub fn key_queue_depth(&self) -> usize {
        self.key_events.len()
    }

    /// Deepest the keyboard queue has ever been.
    ///
    /// A value equal to [`Emulator::key_queue_capacity`] means the queue reached its
    /// limit at least once. Without this a queue that saturated and drained would look
    /// exactly like one that was never busy.
    #[must_use]
    pub const fn key_queue_high_water(&self) -> usize {
        self.key_events.high_water()
    }

    /// Capacity of the keyboard queue.
    #[must_use]
    pub const fn key_queue_capacity(&self) -> usize {
        MAX_KEY_EVENTS
    }

    /// Key events lost to the overflow policy.
    #[must_use]
    pub const fn key_events_dropped(&self) -> u64 {
        self.key_events.dropped()
    }

    /// Overflow policy the keyboard queue applies when full.
    #[must_use]
    pub const fn key_queue_policy(&self) -> OverflowPolicy {
        self.key_events.policy()
    }

    /// Retained capacity of the guest register write buffer.
    ///
    /// This is the buffer whose absence cost roughly one allocation per scanline during a
    /// real boot. A test that measures allocations without reaching this path passes while
    /// the product allocates.
    #[must_use]
    pub fn guest_reg_writes_capacity(&self) -> usize {
        self.guest_reg_writes.capacity()
    }

    /// Retained capacity of the copper pending-write buffer.
    ///
    /// Exposed for allocation measurement. A capacity that stops growing is what makes the
    /// scanline loop allocation-free, and unlike a global allocator hook this works in the
    /// `no_std` profile and on a device. A total allocation count says something allocated;
    /// this says which buffer would have.
    #[must_use]
    pub fn copper_writes_capacity(&self) -> usize {
        self.copper_writes.capacity()
    }

    /// Retained capacity of the early-scanline diagnostic buffer.
    #[must_use]
    pub fn early_video_scanlines_capacity(&self) -> usize {
        self.early_video_scanlines.capacity()
    }

    /// Accumulate mouse movement deltas.
    pub fn mouse_move(&mut self, dx: i16, dy: i16) {
        if let Some(recorder) = self.input_recorder.as_mut() {
            recorder.mouse_move(self.frames_run, dx, dy);
        }
        self.apply_mouse_move(dx, dy);
    }

    /// Apply pointer motion without recording it.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    fn apply_mouse_move(&mut self, dx: i16, dy: i16) {
        self.mouse_dx = self.mouse_dx.saturating_add(dx);
        self.mouse_dy = self.mouse_dy.saturating_add(dy);
        self.mouse_x_counter = self.mouse_x_counter.wrapping_add(dx as u8);
        self.mouse_y_counter = self.mouse_y_counter.wrapping_add(dy as u8);
    }

    /// Set port 2 directions (left, right, up, down in bits 0..3) and fire.
    pub fn joystick(&mut self, directions: u8, fire: bool) {
        let directions = directions & 15;
        if let Some(recorder) = self.input_recorder.as_mut() {
            recorder.joystick(self.frames_run, directions, fire);
        }
        self.apply_joystick(directions, fire);
    }

    fn apply_joystick(&mut self, directions: u8, fire: bool) {
        // FS-UAE 3.2.35 inputdevice.cpp joymousecounter. Each axis
        // changes two quadrature pins. A 0 <-> 3 edge crosses a wrap.
        fn counter(old: u8, horizontal: bool, vertical: bool) -> u8 {
            let pins = (2 * u8::from(horizontal)) | u8::from(horizontal ^ vertical);
            let base = match (old & 3, pins) {
                (0, 3) => old.wrapping_sub(4),
                (3, 0) => old.wrapping_add(4),
                _ => old,
            };
            (base & !3) | pins
        }
        let reg = &mut self.memory.custom_regs[usize::from(custom::JOY1DAT / 2)];
        let [y, x] = reg.to_be_bytes();
        *reg = u16::from_be_bytes([
            counter(y, directions & 1 != 0, directions & 4 != 0),
            counter(x, directions & 2 != 0, directions & 8 != 0),
        ]);
        self.memory.joystick_fire = fire;
    }

    /// Set mouse button state.
    pub fn mouse_button(&mut self, left: bool, right: bool) {
        if let Some(recorder) = self.input_recorder.as_mut() {
            recorder.mouse_buttons(self.frames_run, left, right);
        }
        self.apply_mouse_buttons(left, right);
    }

    /// Apply pointer button state without recording it.
    fn apply_mouse_buttons(&mut self, left: bool, right: bool) {
        self.mouse_left = left;
        self.mouse_right = right;
        self.memory.mouse_left = left;
    }

    /// Run one full frame of the selected video standard.
    ///
    /// Short fields last 312 PAL or 262 NTSC lines. LOF adds one line.
    pub fn run_frame(&mut self) {
        self.run_frame_observed(|_, _| {});
    }

    /// Run one frame and sample the machine immediately before each CPU step.
    /// The second argument is the elapsed base clock count including work in
    /// the current scanline. Observers should never perform device accesses.
    /// Returns the raster sample at VSYNC, which may fall inside a CPU step.
    pub fn run_frame_observed(&mut self, mut observe: impl FnMut(&Self, u64)) -> FieldBoundary {
        // Replayed input is applied here rather than by the caller, so the ordering
        // between input and emulation is a property of the machine. A shell that
        // applied it itself could get the order wrong and would produce a different
        // digest for the same recording.
        self.apply_replayed_input();
        self.frame_ready = false;
        self.audio.begin_frame(self.total_cycles);
        self.first_video_scanline = None;
        self.early_video_scanlines.clear();
        // A guest can change LOF while the field is running. Follow the
        // actual wrap, then return to the starting line for mid-field runs.
        let start = self.chipset.vpos;
        let mut late = 0;
        let boundary = loop {
            let (sample, requests) = self.run_scanline_observed(&mut observe);
            late |= requests;
            if self.chipset.vpos == 0 {
                break sample.unwrap_or_else(|| {
                    let mut sample = self.split_bus().1.field_boundary();
                    sample.intreq &= !late;
                    sample
                });
            }
        };
        let last = self
            .chipset
            .raster()
            .field_last_line(self.chipset.long_field);
        for _ in 0..start.min(last) {
            self.run_scanline_observed(&mut observe);
        }
        self.frames_run = self.frames_run.saturating_add(1);
        boundary
    }

    /// Append the sound of the last frame at 44.1 kHz, left before right.
    ///
    /// Call this once after each [`Self::run_frame`]. A frame that nobody
    /// renders is dropped when the next one starts.
    pub fn render_audio(&mut self, out: &mut Vec<[i16; 2]>) {
        let clock = match self.video_standard() {
            crate::video::VideoStandard::Pal => crate::events::COLOUR_CLOCK_PAL_HZ,
            crate::video::VideoStandard::Ntsc => crate::events::COLOUR_CLOCK_NTSC_HZ,
        };
        // WinUAE 07491870 audio.cpp set_audio, FILTER_SOUND_TYPE_A500/A1200.
        let fixed_filter = !self.chipset.aga;
        self.audio.render(
            self.total_cycles,
            u32::try_from(clock).unwrap_or(u32::MAX),
            fixed_filter,
            out,
        );
    }

    /// Deliver every recorded event scheduled for the current frame.
    ///
    /// Events are consumed in order from a cursor, so a recording is walked once
    /// rather than searched per frame.
    fn apply_replayed_input(&mut self) {
        let frame = self.frames_run;
        let Some((recording, cursor)) = self.replay.take() else {
            return;
        };
        let mut cursor = cursor;
        while let Some(recorded) = recording.events().get(cursor) {
            if recorded.frame != frame {
                break;
            }
            cursor += 1;
            match recorded.event {
                InputEvent::Key { keycode, pressed } => {
                    // A replayed event that the queue refuses is itself deterministic,
                    // and the queue's counters record the loss.
                    let _ = self.apply_key_event(keycode, pressed);
                }
                InputEvent::MouseMove { dx, dy } => self.apply_mouse_move(dx, dy),
                InputEvent::Joystick { directions, fire } => self.apply_joystick(directions, fire),
                InputEvent::MouseButtons { left, right } => {
                    self.apply_mouse_buttons(left, right);
                }
            }
        }
        self.replay = Some((recording, cursor));
    }

    /// Frames completed since construction.
    ///
    /// This is the clock a recording is stamped against.
    #[must_use]
    pub const fn frames_run(&self) -> u64 {
        self.frames_run
    }

    /// Start recording input as it is delivered.
    ///
    /// Recording happens inside the three input entry points, so a recording is
    /// complete by construction: there is no other way input reaches the machine.
    pub fn start_input_recording(&mut self) {
        self.input_recorder = Some(InputRecorder::new());
    }

    /// Stop recording and return what was captured.
    ///
    /// Returns `None` if no recording was running.
    ///
    /// # Errors
    ///
    /// Returns [`ReplayError::FramesOutOfOrder`] if frames went backwards, which
    /// would mean the caller drove the machine backwards.
    pub fn finish_input_recording(&mut self) -> Option<Result<InputRecording, ReplayError>> {
        self.input_recorder.take().map(InputRecorder::finish)
    }

    /// Whether input is being recorded.
    #[must_use]
    pub const fn is_recording_input(&self) -> bool {
        self.input_recorder.is_some()
    }

    /// Replay `recording` from the current frame onwards.
    ///
    /// Events whose frame index is already behind the machine are never applied, so
    /// attach a recording before running any frames.
    pub fn attach_input_replay(&mut self, recording: InputRecording) {
        self.replay = Some((recording, 0));
    }

    /// Recording currently being replayed, if any.
    #[must_use]
    pub fn replayed_recording(&self) -> Option<&InputRecording> {
        self.replay.as_ref().map(|(recording, _)| recording)
    }

    /// Whether every event of an attached recording has been applied.
    #[must_use]
    pub fn replay_exhausted(&self) -> bool {
        self.replay
            .as_ref()
            .is_none_or(|(recording, cursor)| *cursor >= recording.len())
    }

    /// Attach a trace sink and enable CPU execution tracing.
    ///
    /// `limit` bounds the number of recorded instructions; `None` records
    /// without a bound. Attaching a sink resets the recorded count.
    ///
    /// The core neither opens files nor accepts host paths. Transport
    /// ownership, including any buffered writer, belongs to the adapter that
    /// supplies the sink.
    pub fn set_trace_sink(&mut self, sink: Box<dyn TraceSink + Send>, limit: Option<u64>) {
        self.trace_sink = Some(sink);
        self.trace_limit = limit;
        self.trace_count = 0;
    }

    /// Flush the attached trace sink, if any.
    pub fn flush_trace(&mut self) {
        if let Some(sink) = self.trace_sink.as_mut() {
            sink.flush();
        }
    }

    /// Flush and detach the trace sink, disabling tracing.
    pub fn clear_trace_sink(&mut self) {
        self.flush_trace();
        self.trace_sink = None;
        self.trace_limit = None;
    }

    /// Number of instructions recorded through the trace sink.
    #[must_use]
    pub const fn trace_count(&self) -> u64 {
        self.trace_count
    }

    /// Format and write one trace record to the attached sink.
    ///
    /// Does nothing when no sink is attached or the trace limit is reached.
    pub fn write_trace_line(&mut self) {
        if let Some(sink) = self.trace_sink.as_mut() {
            if let Some(limit) = self.trace_limit
                && self.trace_count >= limit
            {
                return;
            }

            let pc = self.cpu.pc;
            let opcode = if self.cpu.prefetch_count > 0 {
                self.cpu.prefetch_queue[0]
            } else {
                self.memory.read_word_internal(pc)
            };
            let (disasm, _) = m68k::dasm::disassemble(pc, opcode, self.cpu.cpu_type);
            let dar = self.cpu.dar;
            let sr = self.cpu.get_sr();

            sink.write_record(format_args!(
                "PC: {:08X} | OP: {:04X} ({:<20}) | D0: {:08X} D1: {:08X} D2: {:08X} D3: {:08X} | A0: {:08X} A1: {:08X} A2: {:08X} A7: {:08X} | SR: {:04X}",
                pc,
                opcode,
                disasm,
                dar[0],
                dar[1],
                dar[2],
                dar[3],
                dar[8],
                dar[9],
                dar[10],
                dar[15],
                sr
            ));

            self.trace_count += 1;
        }
    }

    /// Execute a single CPU instruction (for debugging/tracing).
    pub fn step_instruction(&mut self) {
        self.write_trace_line();
        self.memory.begin_instruction(self.cpu.pc);
        let mut handler = NoOpHleHandler;
        let _ = self
            .cpu
            .step_with_hle_handler(&mut self.memory, &mut handler);
    }

    fn run_floppy_dma_cycles(&mut self, cycles: usize) {
        for _ in 0..cycles {
            {
                let chip_ram = self.memory.chip_ram_mut();
                self.floppy.disk_dma_cycle(chip_ram);
            }
            self.memory.dskbytr.set(self.floppy.dskbytr_val);
        }

        self.chipset.intreq |= self.floppy.take_interrupts();
    }

    fn process_gayle_ide_interrupts(&mut self) {
        let ide = self.memory.ide.borrow();
        if ide.pending_irq && (ide.devcon & 0x02) == 0 {
            self.memory.gayle_irq |= 0x80;
        }

        if (self.memory.gayle_irq & self.memory.gayle_intena & 0x80) != 0 {
            self.chipset.intreq |= crate::custom::INT_PORTS;
        }
    }

    /// Sync live chipset state into the custom register shadow so CPU reads are correct.
    fn sync_readable_regs(&mut self) {
        let regs = &mut self.memory.custom_regs;
        regs[(custom::VPOSR / 2) as usize] = self.chipset.vposr();
        regs[(custom::VHPOSR / 2) as usize] = self.chipset.read_register(custom::VHPOSR);

        regs[(custom::DMACONR / 2) as usize] = self.blitter.status(self.chipset.dmacon);
        regs[(custom::INTENAR / 2) as usize] = self.chipset.intena & 0x7FFF;
        regs[(custom::INTREQR / 2) as usize] = self.chipset.intreq & 0x7FFF;
        regs[(custom::BEAMCON0 / 2) as usize] = self.chipset.read_register(custom::BEAMCON0);
        // SERDATR ($018): TBE (bit 13) + TSRE (bit 12) = transmit buffer empty
        regs[(0x018 / 2) as usize] = 0x3000;
        let potgo = regs[usize::from(custom::POTGO / 2)];
        update_pot_pins(
            &mut regs[usize::from(custom::POTGOR / 2)],
            potgo,
            self.mouse_right,
        );
        // JOY0DAT ($00A): Port 1 mouse quadrature counters
        regs[(0x00A / 2) as usize] =
            (u16::from(self.mouse_y_counter) << 8) | u16::from(self.mouse_x_counter);
        regs[usize::from(custom::DENISEID / 2)] = self.chipset.read_register(custom::DENISEID);
    }

    /// Dispatch a single custom chip register write to the appropriate subsystem.
    pub fn dispatch_register_write(&mut self, offset: u16, value: u16) {
        // FS-UAE inputdevice.cpp JOYTEST. The CPU can preset the upper
        // six bits of each counter without changing the quadrature pins.
        if offset == custom::JOYTEST {
            let [y, x] = value.to_be_bytes();
            self.mouse_x_counter = (self.mouse_x_counter & 3) | (x & !3);
            self.mouse_y_counter = (self.mouse_y_counter & 3) | (y & !3);
            let regs = &mut self.memory.custom_regs;
            regs[usize::from(custom::JOY0DAT / 2)] =
                u16::from_be_bytes([self.mouse_y_counter, self.mouse_x_counter]);
            let stick = &mut regs[usize::from(custom::JOY1DAT / 2)];
            *stick = (*stick & 0x0303) | (value & 0xfcfc);
            return;
        }
        self.split_bus().1.dispatch_register_write(offset, value);
    }

    fn split_bus(&mut self) -> (&mut CpuCore, CustomBus<'_>) {
        (
            &mut self.cpu,
            CustomBus {
                line_start: self.total_cycles,
                mouse_right: self.mouse_right,
                // CE020 synchronizes the Copper at the next absolute CCK
                // boundary strictly before the end of the CPU interval.
                // With one tick of reset skew that falls in the second
                // half of a raster slot, with three in the first half.
                copper_at_slot_end: self.memory.stock_020() && self.cpu_clock.origin == 1,
                memory: &mut self.memory,
                chipset: &mut self.chipset,
                copper: &mut self.copper,
                playfield: &mut self.playfield,
                blitter: &mut self.blitter,
                floppy: &mut self.floppy,
                audio: &mut self.audio,
                sprites: &mut self.sprites,
                copper_writes: &mut self.copper_writes,
            },
        )
    }
}

/// Devices that can progress while the CPU owns an instruction.
pub(crate) struct CustomBus<'a> {
    pub(crate) line_start: u64,
    copper_at_slot_end: bool,
    mouse_right: bool,
    pub(crate) memory: &'a mut AmigaMemory,
    pub(crate) chipset: &'a mut CustomChipState,
    pub(crate) copper: &'a mut CopperState,
    pub(crate) playfield: &'a mut PlayfieldState,
    pub(crate) blitter: &'a mut BlitterState,
    pub(crate) floppy: &'a mut FloppyController,
    pub(crate) audio: &'a mut AudioState,
    sprites: &'a mut SpriteEngine,
    copper_writes: &'a mut Vec<playfield::PaletteWrite>,
}

fn update_pot_pins(pins: &mut u16, potgo: u16, mouse_right: bool) {
    // Digital levels only. The mouse has pull-ups. Unconnected P5/P9
    // retain their last level when released until START discharges them
    // (FS-UAE inputdevice.cpp cap_check). POTGOR survives suspend.
    let outputs = (potgo >> 1) & 0x5500;
    let floating = if potgo & 1 == 0 { *pins & 0x5000 } else { 0 };
    *pins = (potgo & outputs) | ((0x0500 | floating) & !outputs);
    if mouse_right {
        *pins &= !(1 << 10);
    }
}

impl CustomBus<'_> {
    fn attach_bits(&self) -> u16 {
        self.memory.read_custom_reg(custom::ADKCONR)
    }

    pub(crate) fn read_palette(&self, reg: usize) -> u16 {
        self.playfield.read_palette(reg, self.copper_writes)
    }

    pub(crate) fn update_disk_status(&mut self) {
        let mut st: u8 = 0x3C; // default: all status bits high (active-low deasserted)
        // DISK_status_ciaa combines the active-low lines of all selected
        // drives. Empty drives keep their ID. Unpopulated ports have none.
        for (dr, d) in self.floppy.drives.iter().enumerate() {
            if self.floppy.selected & (1 << dr) != 0 || d.drive_id == 0 {
                continue;
            }

            // DSKTRACK0 (bit 4, active low)
            if d.cyl == 0 {
                st &= !0x10;
            }

            // DSKCHANGE (bit 2, active low)
            // Active (0) if there is no disk OR if the disk changed latch is true
            if d.data.is_none() || d.disk_changed {
                st &= !0x04;
            }

            // An empty drive asserts /WPRO. The internal A500 drive
            // reports /RDY directly even when its motor is off.
            if d.data.is_none() {
                st &= !0x08;
            }
            let ready = if d.motor || (dr == 0 && self.memory.timed_cpu_bus()) {
                d.dskready
            } else {
                d.id_bit()
            };
            if ready {
                st &= !0x20;
            }
        }
        self.memory.disk_status = st;
    }

    #[allow(clippy::cast_possible_truncation, clippy::too_many_lines)]
    pub(crate) fn dispatch_register_write(&mut self, offset: u16, value: u16) {
        match offset {
            custom::BEAMCON0 => self.chipset.write_register(offset, value),
            custom::VPOSW => {
                self.chipset.write_register(offset, value);
                self.memory.custom_regs[(custom::VPOSR / 2) as usize] = self.chipset.vposr();
            }
            custom::BPLCON0 => {
                // Timed writes capture the edge at the bus transfer. Direct
                // register dispatch uses the current beam position.
                self.chipset
                    .external_sync(value, u64::from(self.chipset.hpos));
                self.playfield.bplcon0 = value;
            }
            custom::BPLCON1 => self.playfield.bplcon1 = value,
            custom::BPLCON2 => {
                self.memory.custom_regs[usize::from(offset / 2)] = value;
                self.playfield.bplcon2 = value;
            }
            custom::BPLCON3 if self.chipset.aga => self.playfield.bplcon3 = value,
            custom::BPLCON4 if self.chipset.aga => self.playfield.bplcon4 = value,
            custom::CLXCON => self.playfield.collisions.write(offset, value),
            custom::CLXCON2 if self.chipset.aga => {
                self.playfield.collisions.write(offset, value);
            }
            custom::FMODE => self.playfield.fmode = value,
            custom::DIWSTRT | custom::DIWSTOP | custom::DIWHIGH => {
                self.playfield.write_window(offset, value);
            }
            custom::DDFSTRT => self.playfield.ddfstrt = value,
            custom::DDFSTOP => self.playfield.ddfstop = value,
            custom::DMACON => {
                self.chipset.write_register(offset, value);
                self.copper.enabled = self.chipset.dmaen(custom::DMA_COPPER);
                // UAE usehacks(). Only a stock 68000 gets Paula's own rule.
                self.audio
                    .update_dma(self.chipset, !self.memory.timed_cpu_bus());
                self.audio.note_levels(self.attach_bits());
                // On the timed bus COP_start_delay must win a slot before
                // loading COP1LC. Untimed CPUs still restart immediately.
                if !self.memory.timed_cpu_bus()
                    && !self.memory.stock_020()
                    && self.copper.enabled
                    && self.copper.state == crate::copper::CopperExecState::Restart
                {
                    self.copper.reset();
                }
                self.memory.custom_regs[usize::from(custom::DMACONR / 2)] =
                    self.blitter.status(self.chipset.dmacon);
            }
            custom::INTENA | custom::INTREQ => {
                self.chipset.write_register(offset, value);
                self.memory.custom_regs[(custom::INTREQR / 2) as usize] = self.chipset.intreq;
                self.memory.custom_regs[(custom::INTENAR / 2) as usize] = self.chipset.intena;
            }
            custom::COPCON => self.copper.danger = value & 2 != 0,
            custom::COP1LCH..=custom::COP2LCL => {
                self.copper
                    .write_list_pointer(offset, value, self.memory.chip_ram().len());
            }
            custom::COPJMP1 | custom::COPJMP2
                if self.memory.stock_020()
                    || self.memory.timed_cpu_bus() && !self.copper.enabled =>
            {
                use crate::copper::CopperExecState;
                self.copper.ir1 = offset;
                // CPU writes retire after the active Copper slot. With DMA
                // disabled both the dummy read and pointer load remain.
                // CPU strobes during WAIT use two unallocated cycles
                // (FS-UAE COP_strobe_delay1x and COP_strobe_delay2x).
                self.copper.state =
                    if self.copper.enabled && self.copper.state == CopperExecState::Execute {
                        CopperExecState::WaitJump
                    } else if self.copper.enabled {
                        CopperExecState::JumpLoad
                    } else {
                        CopperExecState::JumpRead
                    };
            }
            custom::COPJMP1 => self.copper.strobe_cop1(),
            custom::COPJMP2 => self.copper.strobe_cop2(),
            custom::DSKLEN => {
                let adkcon = self.memory.read_custom_reg(custom::ADKCONR);
                self.floppy.write_dsklen(value, adkcon);
            }
            custom::DSKSYNC => self.floppy.write_dsksync(value),
            custom::DSKPTH => {
                self.floppy.dskpt = (self.floppy.dskpt & 0x0000_FFFF) | (u32::from(value) << 16);
            }
            custom::DSKPTL => {
                self.floppy.dskpt = (self.floppy.dskpt & 0xFFFF_0000) | u32::from(value & 0xFFFE);
            }
            o if (custom::COLOR00..=custom::COLOR31).contains(&o) => {
                // Dispatch in log order. The memory shadow may already
                // contain a later BPLCON2 write from this instruction.
                if custom::palette_read_mode(self.chipset.aga, self.playfield.bplcon2) {
                    return;
                }
                self.chipset.write_register(o, value);
                self.playfield.apply_palette_write(playfield::PaletteWrite {
                    hpos: 0,
                    index: usize::from((o - custom::COLOR00) / 2),
                    value,
                    bplcon3: self.playfield.bplcon3,
                });
            }
            custom::POTGO => {
                update_pot_pins(
                    &mut self.memory.custom_regs[usize::from(custom::POTGOR / 2)],
                    value,
                    self.mouse_right,
                );
            }
            custom::ADKCON => {
                // The CPU path has set the readable copy already.
                let bits = &mut self.memory.custom_regs[usize::from(custom::ADKCONR / 2)];
                if value & 0x8000 == 0 {
                    *bits &= !value;
                } else {
                    *bits |= value & 0x7fff;
                }
                self.audio.note_levels(self.attach_bits());
            }
            custom::AUD0LCH..=custom::AUD3DAT => {
                let channel = usize::from((offset - custom::AUD0LCH) / 0x10);
                let ch = &mut self.audio.channels[channel];
                match offset - u16::try_from(channel).expect("audio channel") * 16 {
                    custom::AUD0LCH => {
                        ch.ptr_reload = (ch.ptr_reload & 0xffff) | (u32::from(value) << 16);
                    }
                    custom::AUD0LCL => {
                        ch.ptr_reload = (ch.ptr_reload & 0xffff_0000) | u32::from(value & !1);
                    }
                    custom::AUD0LEN => ch.len = value,
                    custom::AUD0PER => ch.write_period(value),
                    custom::AUD0VOL => ch.write_volume(value),
                    custom::AUD0DAT => {
                        let adkcon = self.attach_bits();
                        self.chipset.intreq |= self.audio.write_data(
                            channel,
                            value,
                            self.chipset.intreq,
                            adkcon,
                            !self.memory.timed_cpu_bus(),
                        );
                    }
                    _ => {}
                }
                self.audio.note_levels(self.attach_bits());
            }
            o if custom::bitplane_pointers(self.chipset.aga).contains(&o) => {
                let reg_idx = ((o - custom::BPL1PTH) / 2) as usize;
                let plane = reg_idx / 2;
                if plane < self.playfield.bplpt.len() {
                    if reg_idx & 1 == 0 {
                        self.playfield.bplpt[plane] =
                            (self.playfield.bplpt[plane] & 0x0000_FFFF) | (u32::from(value) << 16);
                    } else {
                        self.playfield.bplpt[plane] =
                            (self.playfield.bplpt[plane] & 0xFFFF_0000) | u32::from(value & 0xFFFE);
                    }
                }
            }
            custom::SPR0PTH..=custom::SPR7PTL => {
                self.sprites
                    .write_pointer(offset, value, self.memory.timed_sprite_dma());
            }
            custom::SPR0POS..=custom::SPR7DATB => {
                self.sprites.write_register(self.chipset, offset, value);
            }
            o if (custom::BLTCON0..=custom::BLTADAT).contains(&o) => {
                self.dispatch_blitter_write(o, value);
            }
            _ => {}
        }
    }

    /// Dispatch blitter register writes.
    fn dispatch_blitter_write(&mut self, offset: u16, value: u16) {
        match offset {
            custom::BLTCON0 => self.blitter.bltcon0 = value,
            custom::BLTCON0L => {
                self.blitter.bltcon0 = (self.blitter.bltcon0 & 0xFF00) | (value & 0x00FF);
            }
            custom::BLTCON1 => self.blitter.bltcon1 = value,
            custom::BLTAFWM => self.blitter.bltafwm = value,
            custom::BLTALWM => self.blitter.bltalwm = value,
            custom::BLTCPTH => {
                self.blitter.bltcpt =
                    (self.blitter.bltcpt & 0x0000_FFFF) | (u32::from(value) << 16);
                self.blitter.bltcpt &= (self.memory.chip_ram().len() as u32).wrapping_sub(1);
            }
            custom::BLTCPTL => {
                self.blitter.bltcpt =
                    (self.blitter.bltcpt & 0xFFFF_0000) | u32::from(value & 0xFFFE);
                self.blitter.bltcpt &= (self.memory.chip_ram().len() as u32).wrapping_sub(1);
            }
            custom::BLTBPTH => {
                self.blitter.bltbpt =
                    (self.blitter.bltbpt & 0x0000_FFFF) | (u32::from(value) << 16);
                self.blitter.bltbpt &= (self.memory.chip_ram().len() as u32).wrapping_sub(1);
            }
            custom::BLTBPTL => {
                self.blitter.bltbpt =
                    (self.blitter.bltbpt & 0xFFFF_0000) | u32::from(value & 0xFFFE);
                self.blitter.bltbpt &= (self.memory.chip_ram().len() as u32).wrapping_sub(1);
            }
            custom::BLTAPTH => {
                self.blitter.bltapt =
                    (self.blitter.bltapt & 0x0000_FFFF) | (u32::from(value) << 16);
                self.blitter.bltapt &= (self.memory.chip_ram().len() as u32).wrapping_sub(1);
            }
            custom::BLTAPTL => {
                self.blitter.bltapt =
                    (self.blitter.bltapt & 0xFFFF_0000) | u32::from(value & 0xFFFE);
                self.blitter.bltapt &= (self.memory.chip_ram().len() as u32).wrapping_sub(1);
            }
            custom::BLTDPTH => {
                self.blitter.bltdpt =
                    (self.blitter.bltdpt & 0x0000_FFFF) | (u32::from(value) << 16);
                self.blitter.bltdpt &= (self.memory.chip_ram().len() as u32).wrapping_sub(1);
            }
            custom::BLTDPTL => {
                self.blitter.bltdpt =
                    (self.blitter.bltdpt & 0xFFFF_0000) | u32::from(value & 0xFFFE);
                self.blitter.bltdpt &= (self.memory.chip_ram().len() as u32).wrapping_sub(1);
            }
            custom::BLTCMOD | custom::BLTBMOD | custom::BLTAMOD | custom::BLTDMOD => {
                // Agnus ignores bit zero of every signed blitter modulo.
                let signed = (value & !1).cast_signed();
                match offset {
                    custom::BLTCMOD => self.blitter.bltcmod = signed,
                    custom::BLTBMOD => self.blitter.bltbmod = signed,
                    custom::BLTAMOD => self.blitter.bltamod = signed,
                    _ => self.blitter.bltdmod = signed,
                }
            }
            custom::BLTCDAT => self.blitter.bltcdat = value,
            custom::BLTBDAT => self.blitter.load_bdat(value),
            custom::BLTADAT => self.blitter.bltadat = value,
            custom::BLTSIZE => {
                self.blitter.start_legacy_size_blit(value);
                self.start_blitter_execution();
            }
            custom::BLTSIZV => self.blitter.set_vertical_size(value),
            custom::BLTSIZH => {
                self.blitter.start_horizontal_size_blit(value);
                self.start_blitter_execution();
            }
            _ => {}
        }
    }

    fn start_blitter_execution(&mut self) {
        self.blitter.arm_dma();
        self.memory.custom_regs[usize::from(custom::DMACONR / 2)] =
            self.blitter.status(self.chipset.dmacon);
    }
}

impl Emulator {
    /// Get the current framebuffer contents.
    #[must_use]
    pub fn framebuffer(&self) -> &[u16] {
        &self.framebuffer
    }

    /// Duration of the current field at the selected colour clock and LOF setting.
    #[must_use]
    pub const fn frame_period(&self) -> Duration {
        Duration::from_nanos(self.chipset.raster().field_period_nanos_at(
            self.video_standard().colour_clock_hz(),
            self.chipset.long_field,
        ))
    }

    /// Row that the last field fills in each pair of interlaced picture rows.
    ///
    /// Zero for a long field and one for a short field. `None` without
    /// interlace, where a line covers both rows. The other rows come from the
    /// previous field, which a presenter has to keep.
    #[must_use]
    pub const fn interlaced_row(&self) -> Option<usize> {
        match self.shown_field {
            Some(field) if field.interlaced => Some(!field.long as usize),
            _ => None,
        }
    }

    /// Raster of the field in the framebuffer.
    ///
    /// An A1200 can change it with `BEAMCON0` from one field to the next.
    #[must_use]
    pub const fn raster(&self) -> VideoStandard {
        match self.shown_field {
            Some(field) => field.raster,
            None => self.chipset.raster(),
        }
    }

    /// Video standard of the machine.
    #[must_use]
    pub const fn video_standard(&self) -> VideoStandard {
        self.chipset.video_standard()
    }

    /// Active picture height in framebuffer lines under the current raster.
    ///
    /// The framebuffer itself is always PAL-sized. A presenter must use this
    /// height rather than the buffer height, or an NTSC frame gains 45 lines of
    /// never-written padding at the bottom.
    #[must_use]
    pub const fn active_height(&self) -> u16 {
        self.raster().active_height()
    }

    /// Digest of the rendered frame.
    ///
    /// Not cryptographic; see [`crate::digest`]. Use it to compare two runs, not
    /// to make an integrity claim.
    #[must_use]
    pub fn frame_digest(&self) -> u64 {
        let mut digest = StateDigest::new();
        digest.write_u16_slice(&self.framebuffer);
        digest.finish()
    }

    /// Digest of the emulated machine state.
    ///
    /// Covers the CPU, elapsed cycles, custom register shadow, interrupt and DMA
    /// state, and chip RAM, in a fixed order. Host-owned state such as trace
    /// sinks and media paths is deliberately excluded, so the digest answers
    /// whether the emulated machine reached the same place.
    ///
    /// Not cryptographic; see [`crate::digest`].
    #[must_use]
    pub fn state_digest(&self) -> u64 {
        let mut digest = StateDigest::new();
        digest.write_u32(self.cpu.pc);
        digest.write_u16(self.cpu.get_sr());
        for register in self.cpu.dar {
            digest.write_u32(register);
        }
        digest.write_u64(self.total_cycles);
        digest.write_u32(self.cpu_lead);
        if self.cpu_clock != CpuClock::default() {
            digest.write_u32(self.cpu_clock.phase);
            digest.write_u32(self.cpu_clock.origin);
            digest.write_u32(self.cpu_clock.overlap);
            digest.write_u32(u32::from(self.cpu_clock.data_overlap));
        }
        if self.memory.stock_020() {
            for (until, enable, request) in self.chipset.ipl_writes {
                if until != 0 {
                    digest.write_u64(until);
                    digest.write_u16(enable);
                    digest.write_u16(request);
                }
            }
            digest.write_u32(self.memory.instruction_cache.held);
            for &tag in &self.memory.instruction_cache.tags {
                digest.write_u32(tag);
            }
        }
        if self.events.is_pending(EventType::VSync) {
            digest.write_u16(custom::INT_VERTB);
        }
        digest.write_u16(self.memory.data_bus);
        digest.write_u16_slice(&self.memory.custom_regs);
        digest.write_u16(self.chipset.intreq);
        digest.write_u16(self.chipset.intena);
        digest.write_u16(self.chipset.dmacon);
        self.blitter.write_digest(&mut digest);
        if let Some((high, low)) = self.chipset.sync_latch {
            digest.write_u16(high);
            digest.write_u16(low);
        }
        digest.write_u16(self.chipset.vposr());
        digest.write_u16(self.chipset.vpos);
        digest.write_u16(self.chipset.hpos);
        digest.write_u16(self.chipset.video_standard().digest_tag());
        digest.write_u64(self.frames_run);
        // Keep the historical digest for the reset latch values. Once either
        // video latch is active, include the complete pending edge so states
        // with equal rendered pixels but different future palette behavior
        // remain distinguishable.
        if self.playfield.horizontal_open
            || self.playfield.right_edge.iter().any(|&source| source != 0)
        {
            digest.write_u16(1);
            digest.write_u16(u16::from(self.playfield.horizontal_open));
            digest.write_u16_slice(&self.playfield.right_edge);
        }
        self.chipset.write_raster_digest(&mut digest);
        let collisions = self.playfield.collisions;
        if collisions != playfield::Collisions::default() {
            digest.write_u16(collisions.data);
            digest.write_u16(collisions.control);
            digest.write_u16(collisions.control2);
        }
        // Pending input is machine state. Without it two runs that differ only in a
        // queued keystroke would be reported as identical, which would make the
        // replay determinism claim vacuous.
        digest.write_u64(self.key_events.dropped());
        for (keycode, pressed) in self.key_events.iter() {
            digest.write_u16(u16::from(*keycode));
            digest.write_u16(u16::from(*pressed));
        }
        // Big-endian bytes rather than a cast: the digest must not depend on host
        // byte order, and this needs no MSRV-sensitive conversion.
        digest.write_bytes(&self.mouse_dx.to_be_bytes());
        digest.write_bytes(&self.mouse_dy.to_be_bytes());
        digest.write_u16(u16::from(self.mouse_x_counter));
        digest.write_u16(u16::from(self.mouse_y_counter));
        digest.write_u16(u16::from(self.mouse_left));
        digest.write_u16(u16::from(self.mouse_right));
        let stick = self.memory.read_custom_reg(custom::JOY1DAT);
        if stick != 0 || self.memory.joystick_fire {
            digest.write_u16(stick);
            digest.write_u16(u16::from(self.memory.joystick_fire));
        }
        {
            let cia = self.memory.cia.borrow();
            digest.write_u16(u16::from_le_bytes([cia.bus_phase, cia.timer_phase]));
            digest.write_bytes(&[cia.keyboard_startup, cia.keyboard_retry, cia.keyboard_byte]);
            cia.cia_a.write_digest(&mut digest);
            cia.cia_b.write_digest(&mut digest);
        }
        digest.write_bytes(self.memory.chip_ram());
        // Slow and fast RAM were previously outside the digest, so two runs could
        // differ there and still be reported as the same state.
        digest.write_bytes(self.memory.slow_ram_bytes());
        digest.write_bytes(self.memory.fast_ram_bytes());
        for drive in &self.floppy.drives {
            digest.write_u16(u16::from(drive.cyl));
            digest.write_u16(u16::from(drive.motor));
            digest.write_u32(drive.mfm_pos);
            digest.write_u16(u16::from(drive.dskready));
            digest.write_u16(u16::from(drive.disk_changed));
            digest.write_u16(u16::from(drive.dirty));
            // Drive metadata only. Media contents are in media_digest, which costs
            // far more to compute and is therefore a separate question.
            digest.write_u64(drive.data.as_ref().map_or(0, |data| data.len() as u64));
        }
        digest.finish()
    }

    /// Digest of loaded media contents.
    ///
    /// Kept apart from [`Self::state_digest`] because hashing a hardfile can cost
    /// gigabytes of reads, which a caller comparing machine state after every frame
    /// should not pay. Not cryptographic; see [`crate::digest`].
    ///
    /// Covers floppy images and the Gayle IDE hardfile. It does not cover the ROM,
    /// which does not change, or MFM track buffers, which are derived from the image.
    #[must_use]
    pub fn media_digest(&self) -> u64 {
        let mut digest = StateDigest::new();
        for drive in &self.floppy.drives {
            match drive.data.as_ref() {
                Some(data) => {
                    digest.write_u16(1);
                    digest.write_bytes(data);
                }
                None => digest.write_u16(0),
            }
        }
        match self.memory.ide.borrow().disk_data.as_ref() {
            Some(data) => {
                digest.write_u16(1);
                digest.write_bytes(data);
            }
            None => digest.write_u16(0),
        }
        digest.finish()
    }

    /// Returns `true` if a complete frame has been rendered.
    #[must_use]
    pub const fn is_frame_ready(&self) -> bool {
        self.frame_ready
    }

    /// Clear the frame-ready flag after consuming the frame.
    pub fn clear_frame_ready(&mut self) {
        self.frame_ready = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use m68k::AddressBus;

    #[test]
    fn new_creates_valid_state() {
        let emu = Emulator::new(MemoryConfig::a500());
        assert_eq!(emu.framebuffer.len(), FRAMEBUFFER_SIZE);
        assert!(!emu.frame_ready);
        assert_eq!(emu.total_cycles, 0);
        assert!(emu.events.is_pending(EventType::HSync));
    }

    // FS-UAE 3.2.35 newcpu.cpp m68k_reset2 clears all five condition
    // codes before dispatch. BNE must see Z clear even without a queue.
    #[test]
    fn cold_reset_reads_vectors_and_branches_with_clear_condition_codes() {
        for config in [MemoryConfig::a500(), MemoryConfig::a1200()] {
            let start = 0x0100_0000 - config.rom_size + 8;
            let mut rom = vec![0; config.rom_size as usize];
            rom[..4].copy_from_slice(&0x800_u32.to_be_bytes());
            rom[4..8].copy_from_slice(&start.to_be_bytes());
            rom[8..14].copy_from_slice(&[0x66, 0x02, 0x4e, 0x71, 0x4e, 0x71]);
            let mut emu = Emulator::new(config);
            emu.cpu.set_ccr(0x1f);
            emu.load_rom(&rom);

            assert_eq!(emu.cpu.pc, start);
            assert_eq!(emu.cpu.dar[15], 0x800);
            assert_eq!(emu.cpu.get_sr(), 0x2700);
            assert_eq!(
                emu.cpu.prefetch_count,
                if emu.cpu.prefetch_enabled() { 2 } else { 0 }
            );
            emu.step_instruction();
            assert_eq!(emu.cpu.pc, start + 4);
        }
    }

    #[test]
    fn custom_pointer_low_writes_are_word_aligned() {
        let mut emu = Emulator::new(MemoryConfig::a500());

        emu.dispatch_register_write(custom::BLTDPTH, 0x0001);
        emu.dispatch_register_write(custom::BLTDPTL, 0x2345);
        assert_eq!(emu.blitter.bltdpt, 0x0001_2344);

        emu.dispatch_register_write(custom::BPL1PTH, 0x0002);
        emu.dispatch_register_write(custom::BPL1PTL, 0x3457);
        assert_eq!(emu.playfield.bplpt[0], 0x0002_3456);

        emu.dispatch_register_write(custom::SPR0PTH, 0x0003);
        emu.dispatch_register_write(custom::SPR0PTL, 0x4569);
        assert_eq!(emu.sprites.sprites[0].pt, 0x0003_4568);

        emu.dispatch_register_write(custom::DSKPTH, 0x0004);
        emu.dispatch_register_write(custom::DSKPTL, 0x567B);
        assert_eq!(emu.floppy.dskpt, 0x0004_567A);
    }

    // FS-UAE 3.2.35 DISK_status_ciaa, internal non-ID DF0.
    #[test]
    fn empty_internal_drive_is_write_protected_and_not_ready() {
        let mut emu = Emulator::new(MemoryConfig::a500());
        emu.floppy.disk_select(0xf7);
        emu.update_disk_status();
        assert_eq!(emu.memory.disk_status, 0x20);
        emu.floppy.drives[0].cyl = 1;
        emu.update_disk_status();
        assert_eq!(emu.memory.disk_status, 0x30);
        emu.insert_floppy(0, Vec::new());
        assert_eq!(emu.memory.disk_status, 0x38);
    }

    // FS-UAE 3.2.35 custom.cpp COPJMP and compute_spcflag_copper:
    // DMA enable leaves the dummy read and the pointer load outstanding.
    #[test]
    fn cpu_jump_with_copper_dma_off_waits_for_two_slots() {
        for (reg, target) in [(custom::COPJMP1, 0x200), (custom::COPJMP2, 0x400)] {
            let mut e = Emulator::new(MemoryConfig::a500());
            e.copper.pc = 0x100;
            e.copper.cop1lc = 0x200;
            e.copper.cop2lc = 0x400;
            e.dispatch_register_write(reg, 0);
            e.dispatch_register_write(custom::DMACON, 0x8280);
            assert_eq!(e.copper.pc, 0x100);
            e.copper.dma_slot(&[], 0, 10, false);
            assert_eq!(e.copper.pc, 0x102);
            e.copper.dma_slot(&[], 0, 12, false);
            assert_eq!(e.copper.pc, target);
        }
    }

    // FS-UAE 3.2.35 custom.cpp COP_strobe_delay1x / COP_strobe_delay2x.
    #[test]
    fn a1200_cpu_jump_during_copper_wait_leaves_both_slots_free() {
        use crate::copper::CopperExecState;
        let mut e = Emulator::new(MemoryConfig::a1200());
        e.copper.pc = 0x100;
        e.copper.cop2lc = 0x400;
        e.copper.enabled = true;
        e.copper.state = CopperExecState::Execute;
        e.dispatch_register_write(custom::COPJMP2, 0);
        for (h, pc) in [(10, 0x100), (12, 0x400)] {
            assert!(!e.copper.wants_bus(h, false));
            e.copper.dma_slot(&[], 0, h, false);
            assert_eq!(e.copper.pc, pc);
        }
        assert!(e.copper.wants_bus(14, false));
    }

    #[test]
    fn a_frame_renders_its_sound_once_and_survives_a_snapshot() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.memory.cia_a_pra = 2;
        e.memory.cia.get_mut().cia_a.ddra = 3;
        e.run_frame();
        for (reg, value) in [(custom::AUD0PER, 200), (custom::AUD0VOL, 64)] {
            e.dispatch_register_write(reg, value);
        }
        e.dispatch_register_write(custom::AUD0DAT, 0x4040);
        // The unanswered request ends playback, the converter holds.
        e.run_frame();
        assert!(!e.audio.filter_active);
        let mut out = Vec::new();
        e.render_audio(&mut out);
        // 312 lines of 227 colour clocks last 880.7 samples.
        assert!((880..=882).contains(&out.len()), "{}", out.len());
        assert!(out[100][0] > 8_000 && out[100][1] == 0);
        let length = out.len();
        e.render_audio(&mut out);
        assert_eq!(out.len(), length);

        let mut restored = Emulator::restore(e.suspend().into_state()).unwrap();
        restored.memory.cia_a_pra = 0;
        restored.run_frame();
        assert!(restored.audio.filter_active);
        let mut out = Vec::new();
        restored.render_audio(&mut out);
        assert!((880..=882).contains(&out.len()), "{}", out.len());
        assert!(out[100][0] > 8_000);
    }

    // FS-UAE 3.2.35 audio.cpp AUDxDAT, idle state 0 to 2.
    #[test]
    fn manual_audio_data_requests_the_corresponding_interrupt() {
        let mut e = Emulator::new(MemoryConfig::a500());
        for ch in 0..4 {
            let reg = custom::AUD0DAT + ch * 16;
            // A pending request leaves the channel idle.
            e.chipset.intreq = custom::INT_AUD0 << ch;
            e.dispatch_register_write(reg, 0x5678);
            assert_eq!(e.audio.channels[usize::from(ch)].sample_byte, 0);
            e.chipset.intreq = 0;
            e.dispatch_register_write(reg, 0x1234);
            assert_eq!(e.audio.channels[usize::from(ch)].dat, 0x1234);
            assert_eq!(e.audio.channels[usize::from(ch)].sample_byte, 0x12);
            assert_eq!(e.chipset.intreq, custom::INT_AUD0 << ch);
            e.chipset.intreq = 0;
        }
    }

    // FS-UAE inputdevice.cpp POTGO updates the output before POTGOR
    // is read by the next instruction in the same scanline.
    #[test]
    fn potgo_drives_the_pin_before_the_next_scanline() {
        let mut e = Emulator::new(MemoryConfig::a500());
        for (value, pins) in [(0xc000, 0x4500), (0x8000, 0x0500)] {
            e.dispatch_register_write(custom::POTGO, value);
            assert_eq!(e.memory.read_custom_reg(custom::POTGOR), pins);
        }
    }

    // FS-UAE 3.2.35 inputdevice.cpp POTGOR, mouse and unused port.
    #[test]
    fn potgor_returns_only_data_pins_and_respects_output_direction() {
        let mut emu = Emulator::new(MemoryConfig::a500());
        for (potgo, pressed, expected) in [
            (0, false, 0x0500),
            (0, true, 0x0100),
            (0x3200, false, 0x1400),
        ] {
            emu.mouse_right = pressed;
            emu.memory.write_custom_reg(custom::POTGO, potgo);
            emu.sync_readable_regs();
            assert_eq!(emu.memory.read_custom_reg(custom::POTGOR), expected);
        }
    }

    // FS-UAE 3.2.35 DISK_status_ciaa masks unpopulated connectors.
    #[test]
    fn only_installed_floppy_drives_pull_status_lines_low() {
        let mut emu = Emulator::new(MemoryConfig::a1200());
        for select in [0xef, 0xdf, 0xbf] {
            emu.floppy.disk_select(select);
            emu.update_disk_status();
            assert_eq!(emu.memory.disk_status, 0x3c);
        }
        emu.floppy.disk_select(0xef);
        emu.insert_floppy(1, alloc::vec![]);
        drop(emu.eject_floppy(1));
        assert_eq!(emu.memory.disk_status & 0x1c, 0);
    }

    #[test]
    fn disk_status_reports_active_low_drive_id_bit() {
        let mut emu = Emulator::new(MemoryConfig::a500_plus());
        emu.insert_floppy(1, Vec::new());

        emu.floppy.selected = 0x0D; // DF1 selected, motor off
        emu.floppy.drives[1].drive_id = 0xFFFF_FFFF;
        emu.floppy.drives[1].id_shift_count = 0;
        emu.update_disk_status();
        assert_eq!(emu.memory.disk_status & 0x20, 0);

        emu.floppy.drives[1].drive_id = 0;
        emu.update_disk_status();
        assert_eq!(emu.memory.disk_status & 0x20, 0x20);
    }

    #[test]
    fn blitter_pointers_masked_by_chip_ram_size() {
        // A500 profile has 512KB chip RAM (mask = 0x0007_FFFF)
        let mut emu = Emulator::new(MemoryConfig::a500());
        emu.dispatch_register_write(custom::BLTAPTH, 0x000F); // outside 512KB
        emu.dispatch_register_write(custom::BLTAPTL, 0x0000);
        // 0x000F_0000 & 0x0007_FFFF = 0x0007_0000
        assert_eq!(emu.blitter.bltapt, 0x0007_0000);

        // A1200 profile has 2MB chip RAM (mask = 0x001F_FFFF)
        let mut emu_a1200 = Emulator::new(MemoryConfig::a1200());
        emu_a1200.dispatch_register_write(custom::BLTAPTH, 0x003F); // outside 2MB
        emu_a1200.dispatch_register_write(custom::BLTAPTL, 0x0000);
        // 0x003F_0000 & 0x001F_FFFF = 0x001F_0000
        assert_eq!(emu_a1200.blitter.bltapt, 0x001F_0000);
    }

    fn finish_blit(emu: &mut Emulator) {
        assert!(emu.blitter.busy);
        emu.dispatch_register_write(custom::DMACON, 0x8240);
        // Keep the host fixture independent of CPU and scanline side effects.
        let requests = emu.split_bus().1.advance_blitter(4096);
        emu.chipset.intreq |= requests;
        emu.sync_readable_regs();
        assert!(emu.blitter.done);
    }

    // FS-UAE 3.2.35 custom.cpp BLTxMOD. Agnus ignores bit zero
    // before sign extension, including on negative row increments.
    #[test]
    fn blitter_modulos_are_signed_word_aligned_byte_offsets() {
        let mut emu = Emulator::new(MemoryConfig::a500());
        for reg in [
            custom::BLTAMOD,
            custom::BLTBMOD,
            custom::BLTCMOD,
            custom::BLTDMOD,
        ] {
            emu.dispatch_register_write(reg, 0xfffd);
        }
        let b = &emu.blitter;
        assert_eq!([b.bltamod, b.bltbmod, b.bltcmod, b.bltdmod], [-4; 4]);
    }

    // A500 PAL. Four words plus BLTDMOD=$21 advance D by 40 bytes.
    #[test]
    fn odd_destination_modulo_keeps_successive_blit_rows_aligned() {
        let mut emu = Emulator::new(MemoryConfig::a500());
        let source = [0xaa, 0xbb, 0xcc, 0xdd, 0x11, 0x22, 0x33, 0x44];
        emu.memory.chip_ram_mut()[8..16].copy_from_slice(&source);
        emu.dispatch_register_write(custom::BLTCON0, 0x09f0);
        emu.dispatch_register_write(custom::BLTDPTL, 0x1000);
        emu.dispatch_register_write(custom::BLTDMOD, 0x21);
        emu.dispatch_register_write(custom::BLTSIZE, (2 << 6) | 4);
        finish_blit(&mut emu);
        assert_eq!(&emu.memory.chip_ram()[0x1028..0x1030], &source);
        assert_eq!(emu.blitter.bltdpt, 0x1050);
    }

    #[test]
    fn blitter_execution_completes_and_syncs_state() {
        let mut emu = Emulator::new(MemoryConfig::a500());
        emu.memory.overlay = false;

        // Write some source data to Chip RAM at 0x1000
        emu.memory.write_byte(0x1000, 0xAA);
        emu.memory.write_byte(0x1001, 0xBB);
        emu.memory.write_byte(0x1002, 0xCC);
        emu.memory.write_byte(0x1003, 0xDD);

        // Setup blitter for A->D copy
        // bltcon0 = USE_A | USE_D | 0xF0 (copy A)
        emu.dispatch_register_write(custom::BLTCON0, 0x0F00 | 0x00D0 | 0x00F0);
        // bltapt = 0x1000
        emu.dispatch_register_write(custom::BLTAPTH, 0x0000);
        emu.dispatch_register_write(custom::BLTAPTL, 0x1000);
        // bltdpt = 0x2000
        emu.dispatch_register_write(custom::BLTDPTH, 0x0000);
        emu.dispatch_register_write(custom::BLTDPTL, 0x2000);

        // Trigger blit: 1 row, 2 words wide
        emu.dispatch_register_write(custom::BLTSIZE, (1 << 6) | 2);
        finish_blit(&mut emu);

        // Reading the destination observes the completed blit in either runtime mode.
        let val1 = emu.memory.read_byte(0x2000);
        let val2 = emu.memory.read_byte(0x2001);
        let val3 = emu.memory.read_byte(0x2002);
        let val4 = emu.memory.read_byte(0x2003);

        assert_eq!(val1, 0xAA);
        assert_eq!(val2, 0xBB);
        assert_eq!(val3, 0xCC);
        assert_eq!(val4, 0xDD);

        assert!(!emu.blitter.busy);
        assert!(emu.blitter.done);
        assert_eq!(emu.blitter.bltapt, 0x1004);
        assert_eq!(emu.blitter.bltdpt, 0x2004);
    }

    #[test]
    fn completed_blit_preserves_postincremented_pointers() {
        let mut emu = Emulator::new(MemoryConfig::a500());
        emu.memory.overlay = false;

        for (offset, value) in [0xAA, 0xBB, 0xCC, 0xDD, 0x12, 0x34, 0x56, 0x78]
            .into_iter()
            .enumerate()
        {
            emu.memory.write_byte(0x1000 + offset as u32, value);
        }

        emu.dispatch_register_write(custom::BLTCON0, 0x09F0);
        emu.dispatch_register_write(custom::BLTAPTH, 0x0000);
        emu.dispatch_register_write(custom::BLTAPTL, 0x1000);
        emu.dispatch_register_write(custom::BLTDPTH, 0x0000);
        emu.dispatch_register_write(custom::BLTDPTL, 0x2000);
        emu.dispatch_register_write(custom::BLTSIZE, (1 << 6) | 2);
        finish_blit(&mut emu);

        emu.dispatch_register_write(custom::BLTSIZE, (1 << 6) | 2);
        finish_blit(&mut emu);

        assert_eq!(emu.memory.read_byte(0x2004), 0x12);
        assert_eq!(emu.memory.read_byte(0x2005), 0x34);
        assert_eq!(emu.memory.read_byte(0x2006), 0x56);
        assert_eq!(emu.memory.read_byte(0x2007), 0x78);
        assert_eq!(emu.blitter.bltapt, 0x1008);
        assert_eq!(emu.blitter.bltdpt, 0x2008);
    }

    #[test]
    fn bltcon0l_updates_only_lower_control_byte() {
        let mut emu = Emulator::new(MemoryConfig::a1200());

        emu.dispatch_register_write(custom::BLTCON0, 0xAB00);
        emu.dispatch_register_write(custom::BLTCON0L, 0x00F0);

        assert_eq!(emu.blitter.bltcon0, 0xABF0);
    }

    #[test]
    fn bltsizv_bltsizh_start_extended_blit() {
        let mut emu = Emulator::new(MemoryConfig::a1200());
        emu.memory.overlay = false;

        emu.memory.write_byte(0x1000, 0x12);
        emu.memory.write_byte(0x1001, 0x34);
        emu.memory.write_byte(0x1002, 0x56);
        emu.memory.write_byte(0x1003, 0x78);

        emu.dispatch_register_write(custom::BLTCON0, 0x09F0);
        emu.dispatch_register_write(custom::BLTAPTH, 0x0000);
        emu.dispatch_register_write(custom::BLTAPTL, 0x1000);
        emu.dispatch_register_write(custom::BLTDPTH, 0x0000);
        emu.dispatch_register_write(custom::BLTDPTL, 0x2000);

        emu.dispatch_register_write(custom::BLTSIZV, 1);
        emu.dispatch_register_write(custom::BLTSIZH, 2);
        finish_blit(&mut emu);

        assert_eq!(emu.memory.read_byte(0x2000), 0x12);
        assert_eq!(emu.memory.read_byte(0x2001), 0x34);
        assert_eq!(emu.memory.read_byte(0x2002), 0x56);
        assert_eq!(emu.memory.read_byte(0x2003), 0x78);
        assert!(emu.blitter.done);
    }

    /// Drive one A-to-D area blit and return the resulting machine digest.
    ///
    /// The blit is large enough that a background worker could not reliably
    /// finish before the caller observes the result, which is what made the
    /// previous implementation's timing observable.
    fn run_blit_fixture(rounds: u16, height: u16, width_words: u16) -> (u64, u64) {
        let mut emu = Emulator::new(MemoryConfig::a500());
        emu.memory.overlay = false;

        for index in 0..usize::from(height) * usize::from(width_words) * 4 {
            let value = (index as u16).wrapping_mul(0x9E37).rotate_left(3) ^ 0x5A5A;
            emu.memory.chip_ram[0x1_0000 + index * 2] = (value >> 8) as u8;
            emu.memory.chip_ram[0x1_0000 + index * 2 + 1] = value as u8;
        }

        for round in 0..rounds {
            let destination = 0x3_0000 + u32::from(round) * 0x400;
            emu.dispatch_register_write(custom::BLTCON0, 0x09F0);
            emu.dispatch_register_write(custom::BLTCON1, 0);
            emu.dispatch_register_write(custom::BLTAPTH, 0x0001);
            emu.dispatch_register_write(custom::BLTAPTL, 0x0000);
            emu.dispatch_register_write(custom::BLTDPTH, (destination >> 16) as u16);
            emu.dispatch_register_write(custom::BLTDPTL, destination as u16);
            emu.dispatch_register_write(custom::BLTAMOD, 0);
            emu.dispatch_register_write(custom::BLTDMOD, 0);
            emu.dispatch_register_write(custom::BLTSIZE, (height << 6) | width_words);
            finish_blit(&mut emu);
        }

        (emu.state_digest(), emu.frame_digest())
    }

    /// Pinned digest of the blit fixture on a PAL machine.
    ///
    /// Both runtime profiles must reach this exact value, so the portable and
    /// desktop blitter paths cannot diverge silently.
    ///
    /// The state digest includes CIA timing, LOF, the data bus and CPU lead at the boundary.
    /// The frame digest stays constant because the fixture renders no frame.
    const BLIT_FIXTURE_DIGEST: (u64, u64) = (0x8e27_f5dd_c6cc_7024, 0x42a5_a130_53f1_6d25);

    #[test]
    fn both_runtime_profiles_reach_the_pinned_state() {
        assert_eq!(run_blit_fixture(16, 24, 12), BLIT_FIXTURE_DIGEST);
    }

    #[test]
    fn repeated_blit_runs_reach_the_same_state() {
        let expected = run_blit_fixture(16, 24, 12);
        for round in 1..8 {
            assert_eq!(
                run_blit_fixture(16, 24, 12),
                expected,
                "run {round} diverged, so blitter execution is not deterministic"
            );
        }
    }

    #[test]
    fn completed_blit_requests_the_blitter_interrupt() {
        let mut emu = Emulator::new(MemoryConfig::a500());
        emu.memory.overlay = false;
        emu.memory.write_byte(0x1000, 0x5A);
        emu.memory.write_byte(0x1001, 0xA5);

        emu.dispatch_register_write(custom::BLTCON0, 0x09F0);
        emu.dispatch_register_write(custom::BLTCON1, 0);
        emu.dispatch_register_write(custom::BLTAPTH, 0x0000);
        emu.dispatch_register_write(custom::BLTAPTL, 0x1000);
        emu.dispatch_register_write(custom::BLTDPTH, 0x0000);
        emu.dispatch_register_write(custom::BLTDPTL, 0x2000);
        emu.dispatch_register_write(custom::BLTSIZE, (1 << 6) | 1);
        finish_blit(&mut emu);

        assert!(
            emu.chipset.intreq & custom::INT_BLIT != 0,
            "a completed blit must request the blitter interrupt in both runtime profiles"
        );
        assert_eq!(
            emu.memory.custom_regs[(custom::INTREQR / 2) as usize] & custom::INT_BLIT,
            custom::INT_BLIT,
            "the readable interrupt shadow must show the request"
        );
        assert!(!emu.blitter.busy);
        assert!(emu.blitter.done);
    }

    #[test]
    fn blitter_wait_bit_reads_clear_after_the_blit() {
        let mut emu = Emulator::new(MemoryConfig::a500());
        emu.memory.overlay = false;

        emu.dispatch_register_write(custom::BLTCON0, 0x09F0);
        emu.dispatch_register_write(custom::BLTAPTH, 0x0000);
        emu.dispatch_register_write(custom::BLTAPTL, 0x1000);
        emu.dispatch_register_write(custom::BLTDPTH, 0x0000);
        emu.dispatch_register_write(custom::BLTDPTL, 0x2000);
        emu.dispatch_register_write(custom::BLTSIZE, (32 << 6) | 16);
        finish_blit(&mut emu);

        emu.sync_readable_regs();

        assert_eq!(
            emu.memory.read_custom_reg(custom::DMACONR) & 0x4000,
            0,
            "BBUSY must read clear once the blit is complete"
        );
    }

    #[test]
    fn frame_period_follows_the_colour_clock_not_a_rounded_rate() {
        let emu = Emulator::new(MemoryConfig::a500());
        let period = emu.frame_period();

        // 227 colour clocks x 312 lines at 3,546,895 Hz is 19.968 ms, so the naive
        // 20 ms would be wrong by 32 microseconds per frame.
        assert_eq!(period.as_nanos(), 19_967_887);
        assert_ne!(period, core::time::Duration::from_millis(20));

        // The implied rate is PAL's 50.08 Hz rather than a flat 50.
        let rate = 1.0 / period.as_secs_f64();
        assert!((rate - 50.08).abs() < 0.01, "implied rate was {rate}");
    }

    /// Machine configuration for the given standard, otherwise unchanged.
    fn config_with(standard: VideoStandard) -> MemoryConfig {
        MemoryConfig {
            video_standard: standard,
            ..MemoryConfig::a500()
        }
    }

    #[test]
    fn frame_period_follows_the_selected_standard() {
        let pal = Emulator::new(config_with(VideoStandard::Pal));
        let ntsc = Emulator::new(config_with(VideoStandard::Ntsc));

        assert_eq!(pal.frame_period().as_nanos(), 19_967_887);
        assert_eq!(ntsc.frame_period().as_nanos(), 16_651_557);

        // 60.05 Hz, not the 60 Hz the option is usually labelled with.
        let rate = 1.0 / ntsc.frame_period().as_secs_f64();
        assert!((rate - 60.05).abs() < 0.01, "implied rate was {rate}");
    }

    #[test]
    fn the_beam_wrap_agrees_with_the_frame_length() {
        // This is the assertion that fails if only the frame length follows the
        // standard and the beam wrap stays at PAL's line 311: after one NTSC frame
        // the beam would sit at line 262 instead of back at the top, and it would
        // drift by 50 lines every frame from then on.
        for standard in [VideoStandard::Pal, VideoStandard::Ntsc] {
            let mut emu = Emulator::new(config_with(standard));
            emu.memory.overlay = false;
            assert_eq!(emu.chipset.vpos, 0);
            emu.run_frame();
            assert_eq!(
                emu.chipset.vpos, 0,
                "{standard:?} left the beam at line {} after a full frame",
                emu.chipset.vpos
            );
        }
    }

    #[test]
    fn an_ntsc_frame_costs_fewer_cycles_than_a_pal_frame() {
        let mut pal = Emulator::new(config_with(VideoStandard::Pal));
        let mut ntsc = Emulator::new(config_with(VideoStandard::Ntsc));
        pal.memory.overlay = false;
        ntsc.memory.overlay = false;

        pal.run_frame();
        ntsc.run_frame();

        // A scanline costs the same in both standards, so a frame's cost follows
        // its line count: 262 lines against 312.
        assert!(
            ntsc.total_cycles < pal.total_cycles,
            "an NTSC frame ran {} cycles, not fewer than PAL's {}",
            ntsc.total_cycles,
            pal.total_cycles
        );
    }

    #[test]
    fn active_height_follows_the_selected_standard() {
        let pal = Emulator::new(config_with(VideoStandard::Pal));
        let ntsc = Emulator::new(config_with(VideoStandard::Ntsc));

        assert_eq!(pal.active_height(), 288);
        assert_eq!(ntsc.active_height(), 243);

        // The framebuffer is PAL-sized in both cases, so a presenter that used the
        // buffer height would pad an NTSC frame with 45 never-written lines.
        assert_eq!(pal.framebuffer().len(), FRAMEBUFFER_SIZE);
        assert_eq!(ntsc.framebuffer().len(), FRAMEBUFFER_SIZE);
        assert!(usize::from(ntsc.active_height()) * DISPLAY_WIDTH < FRAMEBUFFER_SIZE);
    }

    #[test]
    fn vposr_and_beamcon0_report_the_selected_standard() {
        let mut pal = Emulator::new(config_with(VideoStandard::Pal));
        let mut ntsc = Emulator::new(config_with(VideoStandard::Ntsc));
        pal.sync_readable_regs();
        ntsc.sync_readable_regs();

        let pal_vposr = pal.memory.custom_regs[(custom::VPOSR / 2) as usize];
        let ntsc_vposr = ntsc.memory.custom_regs[(custom::VPOSR / 2) as usize];
        assert_eq!(pal_vposr & 0x1000, 0, "PAL must not set the NTSC bit");
        assert_eq!(ntsc_vposr & 0x1000, 0x1000, "NTSC must set bit 12");

        let pal_beam = pal.memory.custom_regs[(custom::BEAMCON0 / 2) as usize];
        let ntsc_beam = ntsc.memory.custom_regs[(custom::BEAMCON0 / 2) as usize];
        assert_eq!(pal_beam, custom::BEAMCON0_PAL);
        assert_eq!(ntsc_beam & custom::BEAMCON0_PAL, 0);
    }

    /// Run `frames` frames of a fresh machine under `recording` and digest the result.
    fn replay_fixture(recording: &InputRecording, frames: u64) -> (u64, u64) {
        let mut emu = Emulator::new(MemoryConfig::a500());
        emu.memory.overlay = false;
        emu.attach_input_replay(recording.clone());
        for _ in 0..frames {
            emu.run_frame();
        }
        (emu.state_digest(), emu.frame_digest())
    }

    // FS-UAE 3.2.35 joymousecounter, JOYTEST and CIA-A PRA.
    // Right wraps the X counter. CLR.W JOYTEST retains its low pins.
    #[test]
    fn port_two_joystick_replays_counter_edges_and_active_low_fire() {
        let mut e = Emulator::new(MemoryConfig::a500());
        e.start_input_recording();
        e.joystick(2, true);
        let recorded = e.finish_input_recording().unwrap().unwrap();
        let text = recorded.to_text();
        assert_eq!(text, "rumiga.input-recording.v1\n0 stick 2 1\n");
        let mut replay = Emulator::new(MemoryConfig::a500());
        replay.attach_input_replay(InputRecording::parse(&text).unwrap());
        replay.apply_replayed_input();
        for machine in [&mut e, &mut replay] {
            assert_eq!(machine.memory.read_custom_reg(custom::JOY1DAT), 0xff);
            assert_eq!(machine.memory.read_byte(0xbf_e001) & 0xc0, 0x40);
            machine.dispatch_register_write(custom::JOYTEST, 0);
            assert_eq!(machine.memory.read_custom_reg(custom::JOY1DAT), 3);
            machine.joystick(0, false);
            machine.dispatch_register_write(custom::JOYTEST, 0);
            assert_eq!(machine.memory.read_custom_reg(custom::JOY1DAT), 0);
            assert_eq!(machine.memory.read_byte(0xbf_e001) & 0xc0, 0xc0);
        }
        for bad in ["0 stick 16 0", "0 stick 0 2", "0 stick 1"] {
            assert!(
                InputRecording::parse(&alloc::format!("rumiga.input-recording.v1\n{bad}")).is_err()
            );
        }
    }

    /// Keyboard and mouse input across several frames.
    fn input_fixture() -> InputRecording {
        InputRecording::parse(
            "rumiga.input-recording.v1\n             0 buttons 0 0\n             1 key 40 down\n             2 mouse 5 -3\n             3 key 40 up\n             4 buttons 1 0\n             5 mouse -2 7\n",
        )
        .expect("fixture parses")
    }

    #[test]
    fn the_same_replay_reaches_the_same_state_twice() {
        let recording = input_fixture();

        let first = replay_fixture(&recording, 8);
        let second = replay_fixture(&recording, 8);

        // This is the acceptance criterion for M1-009: same replay, same digest.
        assert_eq!(first, second);
    }

    #[test]
    fn a_different_recording_reaches_a_different_state() {
        let baseline = replay_fixture(&input_fixture(), 8);
        let shifted = InputRecording::parse(
            "rumiga.input-recording.v1\n             0 buttons 0 0\n             1 key 41 down\n             2 mouse 5 -3\n             3 key 41 up\n             4 buttons 1 0\n             5 mouse -2 7\n",
        )
        .expect("variant parses");

        // A digest that could not tell these apart would make the equality above
        // meaningless.
        assert_ne!(baseline.0, replay_fixture(&shifted, 8).0);
    }

    #[test]
    fn replay_delivers_each_event_on_its_own_frame() {
        let recording =
            InputRecording::parse("rumiga.input-recording.v1\n0 buttons 1 0\n2 buttons 0 1\n")
                .expect("fixture parses");
        let mut emu = Emulator::new(MemoryConfig::a500());
        emu.memory.overlay = false;
        emu.attach_input_replay(recording);

        emu.run_frame();
        assert!(emu.mouse_left && !emu.mouse_right);
        emu.run_frame();
        // Frame 1 has no events, so the state from frame 0 persists.
        assert!(emu.mouse_left && !emu.mouse_right);
        emu.run_frame();
        assert!(!emu.mouse_left && emu.mouse_right);
        assert!(emu.replay_exhausted());
    }

    #[test]
    fn recording_captures_what_was_delivered() {
        let mut emu = Emulator::new(MemoryConfig::a500());
        emu.memory.overlay = false;
        emu.start_input_recording();
        assert!(emu.is_recording_input());

        emu.mouse_button(false, false);
        emu.key_event(0x40, true);
        emu.run_frame();
        emu.mouse_move(3, -1);
        emu.mouse_button(true, false);
        emu.run_frame();

        let recording = emu
            .finish_input_recording()
            .expect("a recording was running")
            .expect("frames only advance");
        assert!(!emu.is_recording_input());

        // Frame stamps come from the machine, so the second frame's events carry 1.
        assert_eq!(recording.len(), 4);
        assert_eq!(recording.events()[0].frame, 0);
        assert_eq!(recording.events()[2].frame, 1);
        assert_eq!(recording.last_frame(), Some(1));
    }

    #[test]
    fn a_recording_replays_to_the_state_it_was_captured_from() {
        let mut recorded = Emulator::new(MemoryConfig::a500());
        recorded.memory.overlay = false;
        recorded.start_input_recording();
        recorded.mouse_button(false, false);
        recorded.key_event(0x40, true);
        recorded.run_frame();
        recorded.mouse_move(3, -1);
        recorded.run_frame();
        recorded.key_event(0x40, false);
        recorded.run_frame();
        let expected = (recorded.state_digest(), recorded.frame_digest());
        let recording = recorded
            .finish_input_recording()
            .expect("recording ran")
            .expect("ordered");

        // Round trip through the text form as well, so the format is on the path.
        let reparsed = InputRecording::parse(&recording.to_text()).expect("round trip");
        assert_eq!(replay_fixture(&reparsed, 3), expected);
    }

    #[test]
    fn the_frame_counter_advances_with_the_machine() {
        let mut emu = Emulator::new(MemoryConfig::a500());
        emu.memory.overlay = false;
        assert_eq!(emu.frames_run(), 0);

        emu.run_frame();
        emu.run_frame();

        assert_eq!(emu.frames_run(), 2);
    }

    #[test]
    fn the_state_digest_covers_slow_and_fast_ram() {
        let config = MemoryConfig {
            slow_ram_size: 512 * 1024,
            fast_ram_size: 1024 * 1024,
            ..MemoryConfig::a500()
        };
        let mut baseline = Emulator::new(config.clone());
        let mut mutated = Emulator::new(config);
        baseline.memory.overlay = false;
        mutated.memory.overlay = false;

        mutated.memory.slow_ram[0] ^= 0xFF;

        // Before M1-009 these two would have digested identically.
        assert_ne!(baseline.state_digest(), mutated.state_digest());
    }

    #[test]
    fn the_state_digest_covers_pending_right_edge_palette_indices() {
        let mut baseline = Emulator::new(MemoryConfig::a500());
        let mut pending = Emulator::new(MemoryConfig::a500());
        baseline.playfield.right_edge[12] = 1;
        pending.playfield.right_edge[12] = 2;

        assert_ne!(baseline.state_digest(), pending.state_digest());
    }

    #[test]
    fn the_state_digest_covers_an_open_horizontal_window() {
        let baseline = Emulator::new(MemoryConfig::a500());
        let mut open = Emulator::new(MemoryConfig::a500());
        open.playfield.horizontal_open = true;

        assert_ne!(baseline.state_digest(), open.state_digest());
    }

    #[test]
    fn the_media_digest_is_separate_from_the_state_digest() {
        let mut without = Emulator::new(MemoryConfig::a500());
        let mut with_disk = Emulator::new(MemoryConfig::a500());
        without.memory.overlay = false;
        with_disk.memory.overlay = false;

        with_disk.insert_floppy(0, vec![0xA5; 512]);

        // Media contents are digested apart because hashing a hardfile is expensive.
        assert_ne!(without.media_digest(), with_disk.media_digest());
    }

    #[test]
    fn the_keyboard_queue_reports_saturation_instead_of_swallowing_events() {
        let mut emu = Emulator::new(MemoryConfig::a500());
        let capacity = emu.key_queue_capacity();

        for index in 0..capacity {
            assert_eq!(
                emu.key_event(u8::try_from(index).unwrap_or(0), true),
                QueueAdmission::Accepted
            );
        }

        // Before M1-008 this event vanished with no record: the bound was an unnamed
        // length check and nothing counted the loss.
        assert_eq!(emu.key_event(0x40, true), QueueAdmission::Rejected);

        assert_eq!(emu.key_queue_depth(), capacity);
        assert_eq!(emu.key_queue_high_water(), capacity);
        assert_eq!(emu.key_events_dropped(), 1);
    }

    #[test]
    fn the_keyboard_queue_keeps_what_was_already_typed() {
        let mut emu = Emulator::new(MemoryConfig::a500());
        for index in 0..emu.key_queue_capacity() {
            emu.key_event(u8::try_from(index).unwrap_or(0), true);
        }

        emu.key_event(0x7F, true);

        // RejectNewest preserves typing order, which is why the policy is named.
        assert_eq!(emu.key_events.peek().copied(), Some((0, true)));
    }

    #[test]
    fn the_keyboard_high_water_mark_outlives_the_backlog() {
        let mut emu = Emulator::new(MemoryConfig::a500());
        emu.key_event(0x40, true);
        emu.key_event(0x41, true);
        while emu.key_events.pop().is_some() {}

        // An empty queue that once held two events must not read as never busy.
        assert_eq!(emu.key_queue_depth(), 0);
        assert_eq!(emu.key_queue_high_water(), 2);
        assert_eq!(emu.key_events_dropped(), 0);
    }

    #[test]
    fn state_digest_separates_the_two_standards() {
        let pal = Emulator::new(config_with(VideoStandard::Pal));
        let ntsc = Emulator::new(config_with(VideoStandard::Ntsc));

        // The two machines differ in nothing else, so a digest that ignored the
        // standard would call them identical.
        assert_ne!(pal.state_digest(), ntsc.state_digest());
    }

    #[test]
    fn state_digest_separates_distinct_machine_states() {
        let baseline = run_blit_fixture(1, 4, 4);
        let more_work = run_blit_fixture(2, 4, 4);
        let taller = run_blit_fixture(1, 8, 4);

        assert_ne!(
            baseline, more_work,
            "a second blit must change the machine digest"
        );
        assert_ne!(
            baseline, taller,
            "a taller blit must change the machine digest"
        );
    }

    #[test]
    fn test_mouse_and_keyboard_handling() {
        let mut emu = Emulator::new(MemoryConfig::a500());

        // Test a normal key once the three startup bytes have been acknowledged.
        emu.memory.cia.get_mut().keyboard_startup = 3;
        // 1. Verify keyboard event triggers interrupt on serial port (bit 3)
        // Enable Serial Port interrupt in CIA-A ICR mask (0x08)
        emu.memory.cia.borrow_mut().cia_a.write(0xD, 0x88); // Set bit 7 (SET) and bit 3 (SP)
        assert_eq!(emu.memory.cia.borrow().cia_a.icr_mask & 0x08, 0x08);

        // Queue key press
        emu.key_event(0x10, true); // 'Q' pressed

        // Run scanline to process the queued key
        emu.run_scanline();

        // CIA-A ICR_SP interrupt should be pending
        {
            let cia_a = &emu.memory.cia.borrow().cia_a;
            assert_eq!(cia_a.sdr, 0xDF);
            assert!(cia_a.icr_ir);
            assert_ne!(cia_a.icr_data & 0x08, 0);
        }

        // Reading REG_ICR (0xD) should return the interrupt and clear it
        let icr = emu.memory.cia.borrow_mut().cia_a.read(0xD);
        assert_ne!(icr & 0x08, 0);
        assert!(!emu.memory.cia.borrow().cia_a.icr_ir);

        // 2. Verify mouse deltas and button mapping
        emu.mouse_move(10, -5);
        emu.mouse_button(true, true);

        emu.sync_readable_regs();

        // Left mouse button is active-low in CIA-A PRA bit 6, so reading REG_PRA when pressed should have bit 6 clear
        let pra = emu.memory.read_byte(0x00BF_E001);
        assert_eq!(pra & 0x40, 0); // Bit 6 is 0 (Left mouse button pressed)

        // Right button is active-low in POTGOR bit 10
        let potgor = emu.memory.custom_regs[0x016 / 2];
        assert_eq!(potgor & (1 << 10), 0); // Bit 10 is 0 (Right mouse button pressed)

        // Mouse quadrature counters in JOY0DAT
        let joy0dat = emu.memory.custom_regs[0x00A / 2];
        let x_counter = (joy0dat & 0xFF) as u8;
        let y_counter = ((joy0dat >> 8) & 0xFF) as u8;
        assert_eq!(x_counter, 10);
        assert_eq!(y_counter, 251); // -5 as u8 = 251
    }
}
