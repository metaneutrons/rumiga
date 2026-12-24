// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use m68k::{
    CpuCore, CpuType,
    core::timing_040::Pipeline040,
    fpu::{FloatX80, Fpu040Frame, Fpu040State},
    mmu::atc::{ATC_030_ENTRIES, ATC_ENTRIES, Atc030Entry, AtcEntry},
};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(remote = "CpuType")]
pub(super) enum CpuTypeV1 {
    Invalid,
    M68000,
    M68010,
    M68EC020,
    M68020,
    M68EC030,
    M68030,
    M68EC040,
    M68LC040,
    M68040,
    SCC68070,
    M68060,
}

// CpuCore also holds per-instruction scratch data. Recreate it at a clean
// boundary and keep the wire order and both copy directions in one list.
macro_rules! registers {
    ($($name:ident: $ty:ty,)+) => {
        #[derive(Serialize, Deserialize)]
        struct Registers {
            $( $name: $ty, )+
        }

        impl From<&CpuCore> for Registers {
            fn from(cpu: &CpuCore) -> Self {
                Self { $($name: cpu.$name,)+ }
            }
        }

        impl Registers {
            fn restore(self, cpu: &mut CpuCore) {
                $(cpu.$name = self.$name;)+
            }
        }
    };
}

registers! {
    dar: [u32; 16],
    dar_save: [u32; 16],
    sr_save: u16,
    ppc: u32,
    pc: u32,
    sp: [u32; 8],
    vbr: u32,
    sfc: u32,
    dfc: u32,
    cacr: u32,
    caar: u32,
    itt0: u32,
    itt1: u32,
    dtt0: u32,
    dtt1: u32,
    ir: u32,
    fpiar: u32,
    fpsr: u32,
    fpcr: u32,
    t1_flag: u32,
    t0_flag: u32,
    s_flag: u32,
    m_flag: u32,
    x_flag: u32,
    n_flag: u32,
    not_z_flag: u32,
    v_flag: u32,
    c_flag: u32,
    int_mask: u32,
    int_level: u32,
    stopped: u32,
    change_of_flow: bool,
    address_mask: u32,
    sr_mask: u32,
    instr_mode: u32,
    run_mode: u32,
    exception_processing: bool,
    has_pmmu: bool,
    pmmu_enabled: bool,
    is_pre_68020: bool,
    fpu_just_reset: bool,
    reset_cycles: u32,
    cyc_bcc_notake_b: i32,
    cyc_bcc_notake_w: i32,
    cyc_dbcc_f_noexp: i32,
    cyc_dbcc_f_exp: i32,
    cyc_scc_r_true: i32,
    cyc_movem_w: i32,
    cyc_movem_l: i32,
    cyc_shift: i32,
    cyc_reset: i32,
    virq_state: u32,
    nmi_pending: u32,
    mmu_crp_aptr: u32,
    mmu_crp_limit: u32,
    mmu_srp_aptr: u32,
    mmu_srp_limit: u32,
    mmu_tc: u32,
    mmu_tt0: u32,
    mmu_tt1: u32,
    dacr0: u32,
    dacr1: u32,
    iacr0: u32,
    iacr1: u32,
    cycles_remaining: i32,
    initial_cycles: i32,
    sst_m68000_compat: bool,
    fpu_exception_pending: u8,
    mmu_read_override: Option<(u32, u32)>,
    mmu_write_suppress: Option<u32>,
    pending_fault_wdata: u32,
    cacr_pending_ops: u32,
    loop_mode: bool,
    loop_body_word: u16,
    loop_dbcc_word: u16,
    prefetch_queue: [u16; 2],
    prefetch_count: u8,
    consume_without_prefetch: bool,
    pending_sync_clocks: u32,
    last_exception_vector: Option<u32>,
    fpu_present: bool,
    mmu_sr: u32,
    pcr: u32,
    buscr: u32,
    emulate_unimplemented_060: bool,
    emulate_unimplemented_040: bool,
    emulate_data_traps_060: bool,
    emulate_data_traps_040: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Pipeline040")]
struct Pipeline {
    calculate: i64,
    fetch: i64,
    execute: i64,
    conversion: i64,
    fpu_execute: i64,
    normalization: i64,
    fpu_registers: [i64; 8],
    looped: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Fpu040Frame")]
enum Frame {
    Idle,
    Unimp,
    Busy,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Fpu040State")]
struct Fpu {
    #[serde(with = "Frame")]
    frame: Fpu040Frame,
    pending: bool,
    longs: [u32; 24],
}

#[derive(Serialize, Deserialize)]
struct Translation {
    valid: bool,
    fc: u8,
    page: u32,
    phys_page: u32,
    write_protected: bool,
    stamp: u64,
}

type Bank = [(u32, u32, u8); ATC_ENTRIES];

fn pack_entry(entry: AtcEntry) -> (u32, u32, u8) {
    (entry.page_frame, entry.phys_page, entry.access)
}

fn unpack_entry((page_frame, phys_page, access): (u32, u32, u8)) -> AtcEntry {
    AtcEntry {
        page_frame,
        phys_page,
        access,
    }
}

// Keep the original data bank in place. A cold instruction bank with
// both replacement counters at reset needs no extension to v1.
#[derive(Serialize, Deserialize)]
struct SplitAtc {
    #[serde(with = "super::super::fixed")]
    instructions: Bank,
    data_victim: u8,
    instruction_victim: u8,
}

impl SplitAtc {
    fn capture(cpu: &CpuCore) -> Option<Self> {
        let instructions = cpu.instruction_atc.entries.map(pack_entry);
        let data_victim = cpu.atc.victim;
        let instruction_victim = cpu.instruction_atc.victim;
        if data_victim == 0 && instruction_victim == 0 && instructions == [(0, 0, 0); ATC_ENTRIES] {
            return None;
        }
        Some(Self {
            instructions,
            data_victim,
            instruction_victim,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct CpuCoreV1 {
    #[serde(with = "CpuTypeV1")]
    cpu_type: CpuType,
    registers: Registers,
    fpr: [(u16, u64); 8],
    #[serde(with = "Fpu")]
    fpu_040: Fpu040State,
    write_held: i32,
    overlap_tail: i32,
    #[serde(with = "Pipeline")]
    pipeline_040: Pipeline040,
    #[serde(with = "super::super::fixed")]
    atc: Bank,
    atc_030: [Translation; ATC_030_ENTRIES],
    mru: u8,
    clock: u64,
    shift: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    split_atc: Option<SplitAtc>,
}

// Rumiga has no 060 profile. Its distinct execution pipelines would
// require a dedicated layout before this host could save it losslessly.
fn supported(model: CpuType) -> bool {
    !matches!(model, CpuType::Invalid | CpuType::M68060)
}

pub(super) fn serialize<S: serde::Serializer>(cpu: &CpuCore, out: S) -> Result<S::Ok, S::Error> {
    if !supported(cpu.cpu_type) {
        return Err(serde::ser::Error::custom("unsupported CPU model"));
    }
    CpuCoreV1 {
        cpu_type: cpu.cpu_type,
        registers: Registers::from(cpu),
        fpr: cpu.fpr.map(FloatX80::to_extended),
        fpu_040: cpu.fpu_040,
        write_held: cpu.timing_ext.write_held,
        overlap_tail: cpu.timing_ext.overlap_tail,
        pipeline_040: cpu.timing_ext.pipeline_040.clone(),
        atc: cpu.atc.entries.map(pack_entry),
        split_atc: SplitAtc::capture(cpu),
        atc_030: cpu.atc_030.entries.map(|e| Translation {
            valid: e.valid,
            fc: e.fc,
            page: e.page,
            phys_page: e.phys_page,
            write_protected: e.write_protected,
            stamp: e.stamp,
        }),
        mru: cpu.atc_030.mru,
        clock: cpu.atc_030.clock,
        shift: cpu.atc_030.shift,
    }
    .serialize(out)
}

pub(super) fn deserialize<'de, D: serde::Deserializer<'de>>(input: D) -> Result<CpuCore, D::Error> {
    let v = CpuCoreV1::deserialize(input)?;
    if !supported(v.cpu_type) {
        return Err(serde::de::Error::custom("unsupported CPU model"));
    }
    let mut cpu = CpuCore::new();
    cpu.set_cpu_type(v.cpu_type);
    v.registers.restore(&mut cpu);
    cpu.fpr = v
        .fpr
        .map(|(exp, mantissa)| FloatX80::from_extended(exp, mantissa));
    cpu.fpu_040 = v.fpu_040;
    cpu.timing_ext.write_held = v.write_held;
    cpu.timing_ext.overlap_tail = v.overlap_tail;
    cpu.timing_ext.pipeline_040 = v.pipeline_040;
    cpu.atc.entries = v.atc.map(unpack_entry);
    if let Some(bank) = v.split_atc {
        cpu.instruction_atc.entries = bank.instructions.map(unpack_entry);
        cpu.atc.victim = bank.data_victim;
        cpu.instruction_atc.victim = bank.instruction_victim;
    }
    cpu.atc_030.entries = v.atc_030.map(|e| Atc030Entry {
        valid: e.valid,
        fc: e.fc,
        page: e.page,
        phys_page: e.phys_page,
        write_protected: e.write_protected,
        stamp: e.stamp,
    });
    cpu.atc_030.mru = v.mru;
    cpu.atc_030.clock = v.clock;
    cpu.atc_030.shift = v.shift;
    Ok(cpu)
}
