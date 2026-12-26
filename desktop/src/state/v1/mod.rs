// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Desktop v1 field order and dimensions. Remote derives keep the format
//! independent of the order of the fields in the core. Missing fields are
//! compile errors, so a change to the model requires an explicit decision here.

#![allow(
    clippy::struct_excessive_bools,
    reason = "v1 stores independent hardware flags in fixed positions"
)]

mod cpu;
mod devices;
mod sequences;

use devices::{FloppyStateV1, MemoryStateV1};
use m68k::CpuCore;
use rumiga_core::audio::AudioChannel;
use rumiga_core::audio::AudioDma;
use rumiga_core::audio::AudioLog;
use rumiga_core::audio::AudioPhase;
use rumiga_core::audio::AudioSnapshot;
use rumiga_core::audio::ChannelMix;
use rumiga_core::blitter::BlitterSnapshot;
use rumiga_core::chipset::ChipsetState;
use rumiga_core::copper::CopperExecState;
use rumiga_core::copper::CopperState;
use rumiga_core::emulator::MachineState;
use rumiga_core::emulator::VideoScanlineSnapshot;
use rumiga_core::events::EventSlot;
use rumiga_core::events::SchedulerState;
use rumiga_core::floppy::FloppyState;
use rumiga_core::memory::MemoryState;
use rumiga_core::memory::{CpuClock, CpuTiming, InstructionCache};
use rumiga_core::playfield::{Collisions, PlayfieldState};
use rumiga_core::replay::InputEvent;
use rumiga_core::replay::RecordedInput;
use rumiga_core::replay::RecorderState;
use rumiga_core::replay::RecordingState;
use rumiga_core::sprites::SpriteEngine;
use rumiga_core::sprites::SpriteState;
use rumiga_core::video::VideoStandard;
use rumiga_platform::BoundedQueue;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(remote = "MachineState")]
pub(super) struct MachineStateV1 {
    #[serde(with = "cpu")]
    cpu: CpuCore,
    #[serde(with = "MemoryStateV1")]
    memory: MemoryState,
    #[serde(with = "ChipsetStateV1")]
    chipset: ChipsetState,
    #[serde(with = "SchedulerStateV1")]
    events: SchedulerState,
    #[serde(with = "CopperStateV1")]
    copper: CopperState,
    #[serde(
        serialize_with = "serialize_playfield",
        deserialize_with = "PlayfieldStateV1::deserialize"
    )]
    playfield: PlayfieldState,
    #[serde(with = "BlitterSnapshotV1")]
    blitter: BlitterSnapshot,
    #[serde(with = "FloppyStateV1")]
    floppy: FloppyState,
    #[serde(with = "AudioSnapshotV1")]
    audio: AudioSnapshot,
    #[serde(with = "SpriteEngineV1")]
    sprites: SpriteEngine,
    framebuffer: Vec<u16>,
    frames_run: u64,
    #[serde(with = "sequences::input_recorder")]
    input_recorder: Option<RecorderState>,
    #[serde(with = "sequences::replay")]
    replay: Option<(RecordingState, usize)>,
    trace_limit: Option<u64>,
    trace_count: u64,
    frame_ready: bool,
    total_cycles: u64,
    cpu_lead: u32,
    #[serde(with = "sequences::line")]
    first_video_scanline: Option<VideoScanlineSnapshot>,
    #[serde(with = "sequences::lines")]
    early_video_scanlines: Vec<VideoScanlineSnapshot>,
    #[serde(with = "sequences::line")]
    last_video_scanline: Option<VideoScanlineSnapshot>,
    #[serde(with = "super::keyboard")]
    key_events: BoundedQueue<(u8, bool)>,
    mouse_dx: i16,
    mouse_dy: i16,
    mouse_left: bool,
    mouse_right: bool,
    mouse_x_counter: u8,
    mouse_y_counter: u8,
    #[serde(default, with = "CpuTimingV1", skip_serializing_if = "is_default")]
    cpu_timing: CpuTiming,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "CpuTiming")]
struct CpuTimingV1 {
    #[serde(with = "CpuClockV1")]
    clock: CpuClock,
    #[serde(with = "InstructionCacheV1")]
    instruction_cache: InstructionCache,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "InstructionCache")]
struct InstructionCacheV1 {
    held: u32,
    #[serde(with = "super::fixed")]
    tags: [u32; 64],
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "CpuClock")]
struct CpuClockV1 {
    phase: u32,
    origin: u32,
    overlap: u32,
    data_overlap: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "SchedulerState")]
struct SchedulerStateV1 {
    current_cycle: u64,
    #[serde(with = "sequences::slots")]
    slots: [EventSlot; 7],
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "EventSlot")]
pub(super) struct EventSlotV1 {
    active: bool,
    trigger_cycle: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "VideoStandard")]
enum VideoStandardV1 {
    Pal,
    Ntsc,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "ChipsetState")]
struct ChipsetStateV1 {
    dmacon: u16,
    intena: u16,
    intreq: u16,
    long_field: bool,
    sync_latch: Option<(u16, u16)>,
    vpos: u16,
    hpos: u16,
    color: [u16; 32],
    #[serde(with = "VideoStandardV1")]
    video_standard: VideoStandard,
    #[serde(default)]
    aga: bool,
    #[serde(default)]
    ipl_writes: [(u64, u16, u16); 2],
    #[serde(default)]
    long_line: bool,
    #[serde(default)]
    lol: bool,
    #[serde(default)]
    previous_long: bool,
    #[serde(default, with = "VideoStandardV1")]
    raster: VideoStandard,
    #[serde(default = "pal_beamcon0")]
    beamcon0: u16,
}

// Images without the register come from a machine with a fixed raster.
fn pal_beamcon0() -> u16 {
    VideoStandard::Pal.beamcon0()
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "BlitterSnapshot")]
struct BlitterSnapshotV1 {
    bltcon0: u16,
    bltcon1: u16,
    bltafwm: u16,
    bltalwm: u16,
    bltapt: u32,
    bltbpt: u32,
    bltcpt: u32,
    bltdpt: u32,
    bltamod: i16,
    bltbmod: i16,
    bltcmod: i16,
    bltdmod: i16,
    bltsize: u16,
    vblitsize: u32,
    hblitsize: u32,
    bltadat: u16,
    bltbdat: u16,
    bltcdat: u16,
    row: u32,
    column: u32,
    a_previous: u16,
    pending_d: Option<(u32, u16)>,
    fill_carry: bool,
    line_dot: bool,
    word_clocks: u8,
    irq_delay: u8,
    zero: bool,
    bltbold: u16,
    bltbhold: u16,
    busy: bool,
    done: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    spill_writes: Vec<(u32, u64, u16)>,
}

// Only trailing, reset latches may be omitted from v1 sequences.
// The core validates the Copper mask and delay as an inseparable pair.
fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "CopperState")]
struct CopperStateV1 {
    cop1lc: u32,
    cop2lc: u32,
    pc: u32,
    ir1: u16,
    ir2: u16,
    #[serde(with = "CopperExecStateV1")]
    state: CopperExecState,
    enabled: bool,
    danger: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    irq_mask: u16,
    #[serde(default, skip_serializing_if = "is_default")]
    irq_delay: u8,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "CopperExecState")]
enum CopperExecStateV1 {
    Idle,
    FetchFirst,
    FetchSecond,
    Execute,
    Restart,
    JumpRead,
    JumpLoad,
    CompareDelay,
    /// CPU jump while the Copper is waiting. The first slot stays free.
    WaitJump,
    /// Discard the old list word without claiming a transfer.
    WaitLoad,
}

// The v1 tuple can omit trailing defaults only. Keep the original
// palette-only layout when the latches, the edge and the collisions are clear.
macro_rules! playfield_layout {
    ($name:ident, $($derive:ident),+ ; $($latch:meta),* ; $($edge:meta),*) => {
        #[derive($($derive),+)]
        #[serde(remote = "PlayfieldState")]
        struct $name {
            bplcon0: u16,
            bplcon1: u16,
            bplcon2: u16,
            ddfstrt: u16,
            ddfstop: u16,
            diwstrt: u16,
            diwstop: u16,
            diw_active: bool,
            diwhigh: u16,
            bplcon3: u16,
            bplcon4: u16,
            fmode: u16,
            bplpt: [u32; 8],
            bpldat: [u16; 8],
            color: [u16; 32],
            #[serde(with = "super::fixed")]
            color_aga: [u32; 256],
            $(#[$latch])*
            diwhigh_written: bool,
            $(#[$latch])*
            horizontal_open: bool,
            $(#[$edge])*
            right_edge: [u16; 30],
            #[serde(default, with = "CollisionsV1", skip_serializing_if = "is_default")]
            collisions: Collisions,
        }
    };
}

playfield_layout!(PlayfieldStateV1, Serialize, Deserialize; serde(default, skip_serializing_if = "core::ops::Not::not"); serde(default, skip_serializing_if = "is_default"));
playfield_layout!(PlayfieldWithEdge, Serialize;; serde(skip_serializing_if = "is_default"));
playfield_layout!(PlayfieldWithCollisions, Serialize;;);

#[derive(Serialize, Deserialize)]
#[serde(remote = "Collisions")]
struct CollisionsV1 {
    data: u16,
    control: u16,
    control2: u16,
}

fn serialize_playfield<S: serde::Serializer>(
    pf: &PlayfieldState,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if !is_default(&pf.collisions) {
        PlayfieldWithCollisions::serialize(pf, serializer)
    } else if !pf.horizontal_open && is_default(&pf.right_edge) {
        PlayfieldStateV1::serialize(pf, serializer)
    } else {
        PlayfieldWithEdge::serialize(pf, serializer)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "VideoScanlineSnapshot")]
pub(super) struct VideoScanlineSnapshotV1 {
    vpos: u16,
    framebuffer_line: u16,
    hstart: u16,
    hstop: u16,
    vstart: u16,
    vstop: u16,
    bplcon0: u16,
    bplcon1: u16,
    ddfstrt: u16,
    ddfstop: u16,
    bpl1mod: u16,
    bpl2mod: u16,
    bplpt: [u32; 8],
    #[serde(with = "super::planes")]
    bitplane_words: [[u16; 48]; 8],
    num_planes: usize,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "SpriteEngine")]
struct SpriteEngineV1 {
    #[serde(with = "sequences::sprites")]
    sprites: [SpriteState; 8],
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "SpriteState")]
pub(super) struct SpriteStateV1 {
    pt: u32,
    pos: u16,
    ctl: u16,
    data_a: [u16; 4],
    data_b: [u16; 4],
    armed: bool,
    active: bool,
    dma_enabled: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "AudioPhase")]
enum AudioPhaseV1 {
    Idle,
    Prime,
    First,
    Playing(u16),
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "AudioChannel")]
pub(super) struct AudioChannelV1 {
    ptr: u32,
    len: u16,
    period: u16,
    volume: u16,
    dat: u16,
    ptr_reload: u32,
    len_counter: u16,
    period_counter: u16,
    sample_byte: i8,
    high_byte: bool,
    dma_enabled: bool,
    irq_pending: bool,
    #[serde(default, with = "AudioPhaseV1", skip_serializing_if = "is_default")]
    phase: AudioPhase,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "ChannelMix")]
pub(super) struct ChannelMixV1 {
    left_pct: u8,
    right_pct: u8,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "AudioDma")]
struct AudioDmaV1 {
    irq_delay: [u8; 4],
    requests: u8,
    grants: u8,
    #[serde(default)]
    output_volume: [u8; 4],
    #[serde(default = "unknown_reloads")]
    reloads: u8,
    #[serde(default)]
    words: [u16; 4],
}

fn unknown_reloads() -> u8 {
    AudioDma::UNKNOWN_RELOADS
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "AudioSnapshot")]
struct AudioSnapshotV1 {
    #[serde(with = "sequences::channels")]
    channels: [AudioChannel; 4],
    #[serde(with = "sequences::channel_mix")]
    channel_mix: [ChannelMix; 4],
    frac_accum: u32,
    filter_state_l: f32,
    filter_state_r: f32,
    filter_active: bool,
    filter_initialized: bool,
    #[serde(default, with = "AudioDmaV1", skip_serializing_if = "is_default")]
    dma: AudioDma,
    #[serde(skip)]
    log: AudioLog,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "InputEvent")]
enum InputEventV1 {
    Key { keycode: u8, pressed: bool },
    MouseMove { dx: i16, dy: i16 },
    MouseButtons { left: bool, right: bool },
    Joystick { directions: u8, fire: bool },
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "RecordedInput")]
pub(super) struct RecordedInputV1 {
    frame: u64,
    #[serde(with = "InputEventV1")]
    event: InputEvent,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "RecordingState")]
pub(super) struct RecordingStateV1 {
    #[serde(with = "sequences::events")]
    events: Vec<RecordedInput>,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "RecorderState")]
pub(super) struct RecorderStateV1 {
    #[serde(with = "sequences::events")]
    events: Vec<RecordedInput>,
    last_buttons: Option<(bool, bool)>,
}
