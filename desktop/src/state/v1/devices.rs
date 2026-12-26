// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use super::{VideoStandardV1, cpu::CpuTypeV1, sequences};
use m68k::CpuType;
use rumiga_core::a2065::A2065State;
use rumiga_core::cia::CiaPair;
use rumiga_core::cia::CiaState;
use rumiga_core::cia::CiaTimerStats;
use rumiga_core::floppy::DriveState;
use rumiga_core::floppy::DskDmaState;
use rumiga_core::floppy::FloppyState;
use rumiga_core::ide::AtaController;
use rumiga_core::ide::DataDirection;
use rumiga_core::ide::HdfGeometrySource;
use rumiga_core::ide::RdbGeometry;
use rumiga_core::memory::MemoryConfig;
use rumiga_core::memory::MemoryState;
use rumiga_core::network::NetworkCounters;
use rumiga_core::{network::MacAddress, video::VideoStandard};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Serialize, Deserialize)]
#[serde(remote = "MemoryConfig")]
struct MemoryConfigV1 {
    chip_ram_size: u32,
    slow_ram_size: u32,
    fast_ram_size: u32,
    rom_size: u32,
    #[serde(with = "CpuTypeV1")]
    cpu_type: CpuType,
    gayle_cia_decode: bool,
    #[serde(with = "VideoStandardV1")]
    video_standard: VideoStandard,
    #[serde(default, skip_serializing_if = "super::is_default")]
    aga: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "MemoryState")]
pub(super) struct MemoryStateV1 {
    #[serde(with = "MemoryConfigV1")]
    config: MemoryConfig,
    data_bus: u16,
    #[serde(with = "serde_bytes")]
    chip_ram: Vec<u8>,
    #[serde(with = "serde_bytes")]
    slow_ram: Vec<u8>,
    #[serde(with = "serde_bytes")]
    fast_ram: Vec<u8>,
    #[serde(with = "serde_bytes")]
    rom: Vec<u8>,
    rom_drive_step_patch_applied: bool,
    overlay: bool,
    #[serde(with = "super::super::fixed")]
    custom_regs: [u16; 256],
    reg_write_log: Vec<(u16, u16)>,
    cia_a_pra: u8,
    cia_b_prb_dirty: bool,
    disk_status: u8,
    mouse_left: bool,
    #[serde(with = "CiaPairV1")]
    cia: CiaPair,
    dskbytr: u16,
    gayle_irq: u8,
    gayle_intena: u8,
    gayle_config: u8,
    gayle_status: u8,
    gayle_id_cnt: u8,
    #[serde(with = "AtaControllerV1")]
    ide: AtaController,
    #[serde(with = "A2065StateV1")]
    a2065: A2065State,
    #[serde(default, skip_serializing_if = "super::is_default")]
    joystick_fire: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "AtaController")]
struct AtaControllerV1 {
    status: u8,
    error: u8,
    nsector: u8,
    sector: u8,
    lcyl: u8,
    hcyl: u8,
    select: u8,
    devcon: u8,
    command: u8,
    command_log: Vec<u8>,
    #[serde(with = "serde_bytes")]
    data_buffer: Vec<u8>,
    data_index: usize,
    #[serde(with = "DataDirectionV1")]
    data_direction: DataDirection,
    #[serde(with = "serde_bytes")]
    disk_data: Option<Vec<u8>>,
    hdf_dirty: bool,
    pending_irq: bool,
    cylinders: u16,
    heads: u8,
    sectors_per_track: u16,
    #[serde(with = "HdfGeometrySourceV1")]
    geometry_source: HdfGeometrySource,
    #[serde(with = "RdbGeometryV1")]
    rdb_geometry: RdbGeometry,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "DataDirection")]
enum DataDirectionV1 {
    None,
    Read,
    Write,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "HdfGeometrySource")]
enum HdfGeometrySourceV1 {
    None,
    IdeFallback,
    Rdb,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "RdbGeometry")]
struct RdbGeometryV1 {
    detected: bool,
    usable: bool,
    checksum_valid: bool,
    block_index: u32,
    checksum_longwords: u32,
    block_size_bytes: u32,
    cylinders: u32,
    heads: u32,
    sectors_per_track: u32,
    declared_bytes: u64,
    fits_in_image: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "A2065State")]
struct A2065StateV1 {
    enabled: bool,
    configured: bool,
    shut_up: bool,
    base_address: Option<u32>,
    map_hi: u8,
    map_lo: u8,
    #[serde(with = "mac")]
    mac_address: MacAddress,
    #[serde(with = "serde_bytes")]
    ram: Vec<u8>,
    #[serde(with = "super::super::fixed")]
    csr: [u16; 128],
    rap: u16,
    initialized: bool,
    mode: u16,
    logical_address_filter: u64,
    receive_ring_addr: u32,
    receive_ring_len: usize,
    transmit_ring_addr: u32,
    transmit_ring_len: usize,
    receive_ring_offset: usize,
    transmit_ring_offset: usize,
    loopback_enabled: bool,
    transmitted_frames: VecDeque<Vec<u8>>,
    pending_receive_frames: VecDeque<Vec<u8>>,
    link_up: bool,
    #[serde(with = "NetworkCountersV1")]
    counters: NetworkCounters,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "NetworkCounters")]
#[expect(
    clippy::struct_field_names,
    reason = "remote field names match NetworkCounters"
)]
struct NetworkCountersV1 {
    tx_packets: u64,
    rx_packets: u64,
    dropped_packets: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "CiaTimerStats")]
struct CiaTimerStatsV1 {
    start_writes: u64,
    stop_writes: u64,
    force_load_writes: u64,
    auto_start_writes: u64,
    underflows: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "CiaState")]
struct CiaStateV1 {
    pra: u8,
    prb: u8,
    ddra: u8,
    ddrb: u8,
    timer_a: u16,
    timer_a_latch: u16,
    #[serde(with = "CiaTimerStatsV1")]
    timer_a_stats: CiaTimerStats,
    timer_b: u16,
    timer_b_latch: u16,
    #[serde(with = "CiaTimerStatsV1")]
    timer_b_stats: CiaTimerStats,
    start_delay: [u8; 2],
    irq_delay: u8,
    cra: u8,
    crb: u8,
    icr_data: u8,
    icr_mask: u8,
    icr_ir: bool,
    tod: [u8; 3],
    tod_alarm: [u8; 3],
    tod_running: bool,
    tod_latched: bool,
    tod_latch: [u8; 3],
    sdr: u8,
    register_write_counts: [u64; 16],
    last_register_writes: [u8; 16],
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "CiaPair")]
struct CiaPairV1 {
    bus_phase: u8,
    keyboard_startup: u8,
    keyboard_retry: u8,
    keyboard_byte: u8,
    #[serde(with = "CiaStateV1")]
    cia_a: CiaState,
    #[serde(with = "CiaStateV1")]
    cia_b: CiaState,
    #[serde(default, skip_serializing_if = "super::is_default")]
    timer_phase: u8,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "FloppyState")]
pub(super) struct FloppyStateV1 {
    #[serde(with = "sequences::drives")]
    drives: [DriveState; 4],
    selected: u8,
    side: u8,
    direction: u8,
    prev_step: bool,
    prev_prb: u8,
    dsklen: u16,
    prev_dsklen: u16,
    #[serde(with = "DskDmaStateV1")]
    dma_state: DskDmaState,
    dma_enable: bool,
    dsk_length: u16,
    dsksync: u16,
    word: u16,
    bit_offset: u8,
    disk_hpos: u16,
    vsync_count: u32,
    fifo: [u16; 3],
    fifo_len: u8,
    grants: u8,
    block_delay: u8,
    pending_sync_irq: bool,
    pending_blk_irq: bool,
    dskpt: u32,
    dskbytr_val: u16,
    speed_percent: u16,
    dma_word_accumulator: u32,
    write_buffer: Vec<u16>,
    #[serde(default)]
    ntsc: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "DriveState")]
pub(super) struct DriveStateV1 {
    #[serde(with = "serde_bytes")]
    data: Option<Vec<u8>>,
    mfm_track: Vec<u16>,
    cyl: u8,
    motor: bool,
    mfm_pos: u32,
    bit_ticks: u32,
    drive_id: u32,
    id_shift_count: u8,
    dskready_up_time: u16,
    dskready: bool,
    disk_changed: bool,
    dirty: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "DskDmaState")]
enum DskDmaStateV1 {
    Off,
    Read,
    Write,
}

mod mac {
    use super::{Deserialize, MacAddress, Serialize};
    use serde::{Deserializer, Serializer, de::Error};

    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "Serde passes field references"
    )]
    pub fn serialize<S: Serializer>(mac: &MacAddress, out: S) -> Result<S::Ok, S::Error> {
        (mac.octets(),).serialize(out)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<MacAddress, D::Error> {
        let (octets,) = Deserialize::deserialize(input)?;
        MacAddress::from_unicast_octets(octets).map_err(D::Error::custom)
    }
}
