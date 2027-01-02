//! Reference-only insertion points. Every anchor must match once in its pinned source.
use super::observe::Tap;

pub fn win(suite: &str, unit: &str) -> &'static [Tap] {
    match (suite, unit) {
        ("audio", "audio") => WIN_AUDIO_AUDIO,
        ("audio", "custom") => WIN_AUDIO_CUSTOM,
        ("copper", "custom") => WIN_COPPER_CUSTOM,
        ("bitplanes", "custom") => WIN_BITPLANES_CUSTOM,
        ("bitplanes", "blitter") => WIN_BITPLANES_BLITTER,
        ("blitter", "blitter") => WIN_BLITTER_BLITTER,
        ("blitter", "custom") => WIN_BLITTER_CUSTOM,
        ("sprites", "custom") => WIN_SPRITES_CUSTOM,
        ("disk", "disk") => WIN_DISK_DISK,
        ("disk", "custom") => WIN_DISK_CUSTOM,
        ("boot", "cia") => WIN_BOOT_CIA,
        ("keyboard_mcu", "kbmcu/keyboard_mcu_6500_1") => WIN_KEYBOARD_MCU_KEYBOARD_MCU_6500_1,
        ("keyboard_mcu", "cia") => WIN_KEYBOARD_MCU_CIA,
        ("keyboard_mcu", "custom") => WIN_KEYBOARD_MCU_CUSTOM,
        ("blocks", "disk") => WIN_BLOCKS_DISK,
        ("blocks", "custom") => WIN_BLOCKS_CUSTOM,
        ("interrupts", "cia") => WIN_INTERRUPTS_CIA,
        ("ports", "cia") => WIN_PORTS_CIA,
        _ => &[],
    }
}
// Each call site of the audio tap already follows a completed transition.
const WIN_AUDIO_AUDIO: &[Tap] = &[
    Tap::Before(
        "#include \"rumiga-audio.inc\"",
        "#define rumiga_audio rumiga_audio_file\n",
    ),
    Tap::After(
        "#include \"rumiga-audio.inc\"",
        r#"
#undef rumiga_audio
static void rumiga_audio(uint32_t remaining)
{
    rumiga_audio_file(remaining);
    static unsigned last[4];
    for (int nr = 0; nr < 4; nr++) {
        const auto &c = audio_channel[nr];
        unsigned sample = (uint8_t)(c.data.current_sample & c.data.adk_mask);
        unsigned level = sample | c.data.audvol << 8;
        if (level == last[nr]) continue;
        last[nr] = level;
        fprintf(stderr,"DMA %llu level %d %x %d\n",(unsigned long long)((get_cycles()-remaining)*8/CYCLE_UNIT),nr,sample,c.data.audvol);
    }
}
"#,
    ),
];
const WIN_AUDIO_CUSTOM: &[Tap] = &[
    Tap::After(
        "rga->auddat = (paula_dmal_2nd_bit ? 0x100 : 0) | nr;",
        r#"
fprintf(stderr,"DMA %llu grant %d %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),nr,*pt&0x7fffe);
"#,
    ),
    Tap::After(
        "static void dmal_emu_audio(struct rgabuf *rga, int nr)\n{",
        r#"
fprintf(stderr,"DMA %llu fetch %d %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),nr,rga->pv&0x7fffe);
"#,
    ),
    Tap::After(
        "void event_doint_delay_do_ext(uae_u32 v)\n{",
        r#"
if (v & 0x780 & ~intreq) fprintf(stderr,"DMA %llu irq %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(v & 0x780 & ~intreq));
"#,
    ),
];
const WIN_COPPER_CUSTOM: &[Tap] = &[
    Tap::After(
        "&cop_state.ip, cop_state.cycle_alloc);",
        r#"
fprintf(stderr,"DMA %llu grant %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(cop_state.ip));
"#,
    ),
    Tap::After(
        "&cop_state.dummyip);",
        r#"
fprintf(stderr,"DMA %llu grant %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(0));
"#,
    ),
    Tap::After(
        "uae_u16 data = chipmem_wget_indirect(ip);",
        r#"
fprintf(stderr,"DMA %llu read %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(ip));

fprintf(stderr,"DMA %llu data %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(data));
"#,
    ),
    Tap::After(
        "static void custom_wput_copper(uaecptr pt, uaecptr addr, uae_u32 value, int noget)\n{",
        r#"
fprintf(stderr,"DMA %llu move %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(((addr & 0x1fe)<<16)|value));
"#,
    ),
];
const WIN_BITPLANES_CUSTOM: &[Tap] = &[
    Tap::After(
        "rga->bpldat = bpl | (domod ? 8 : 0);",
        r#"
fprintf(stderr,"DMA %llu select %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),plane,domod);
"#,
    ),
    Tap::After(
        "r->bplmod = mod;",
        r#"
fprintf(stderr,"DMA %llu grant %x %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),bpl+1,bplpt[bpl]&0x7fffe,mod&0xffff);
"#,
    ),
    Tap::After(
        "write_drga_dat_bpl16(r->reg, pt, dat);",
        r#"
fprintf(stderr,"DMA %llu fetch %x %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),num+1,pt&0x7fffe,dat);
"#,
    ),
    Tap::After(
        "static void custom_wput_copper(uaecptr pt, uaecptr addr, uae_u32 value, int noget)\n{",
        r#"
fprintf(stderr,"DMA %llu move %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),addr & 0x1fe,value);
"#,
    ),
];
const WIN_BITPLANES_BLITTER: &[Tap] = &[Tap::After(
    "chipmem_wput_indirect(addr, w);",
    r#"
        fprintf(stderr,"DMA %llu D %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),addr & 0x7fffe,w);
"#,
)];
const WIN_BLITTER_BLITTER: &[Tap] = &[
    Tap::After(
        "chipmem_wput_indirect(addr, w);",
        r#"
fprintf(stderr,"DMA %llu D %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)addr,(unsigned)w);
"#,
    ),
    Tap::After(
        "blt_info.bltcdat = chipmem_wget_indirect(blt_info.bltcpt);\n\t\t\tregs.chipset_latch_rw = blt_info.bltcdat;",
        r#"
fprintf(stderr,"DMA %llu C %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)blt_info.bltcpt,(unsigned)blt_info.bltcdat);
"#,
    ),
    Tap::After(
        "blt_info.bltadat = dat = chipmem_wget_indirect(pt);",
        r#"
fprintf(stderr,"DMA %llu A %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)pt,(unsigned)dat);
"#,
    ),
    Tap::After(
        "blt_info.bltbdat = dat = chipmem_wget_indirect(pt);",
        r#"
fprintf(stderr,"DMA %llu B %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)pt,(unsigned)dat);
"#,
    ),
    Tap::After(
        "blt_info.bltcdat = dat = chipmem_wget_indirect(pt);",
        r#"
fprintf(stderr,"DMA %llu C %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)pt,(unsigned)dat);
"#,
    ),
];
const WIN_BLITTER_CUSTOM: &[Tap] = &[Tap::After(
    "generate_dma_requests();",
    r#"
    if (get_cycles() > 0) {
        static unsigned prev;
        unsigned pins = (blit_busy(true) ? 0x4000 : 0) | (blt_info.blitzero ? 0x2000 : 0) | (intreq & 0x40);
        if (pins!=prev) {
            fprintf(stderr,"DMA %llu pins %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),pins);
            prev=pins;
        }
    }
"#,
)];
const WIN_SPRITES_CUSTOM: &[Tap] = &[
    Tap::Before(
        "rga->sprdat = dat;",
        r#"fprintf(stderr,"DMA %llu select %x %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),reg,0,0);
"#,
    ),
    Tap::Before(
        "write_rga_update(r, &s->pt);\n\t\t\t}",
        r#"fprintf(stderr,"DMA %llu grant %x %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),r->reg,s->pt&0x7fffe,0);
"#,
    ),
    Tap::Before(
        "regs.chipset_latch_rw = sdat;",
        r#"fprintf(stderr,"DMA %llu fetch %x %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),r->reg,pt&0x7fffe,sdat);
"#,
    ),
];
const WIN_DISK_DISK: &[Tap] = &[
    Tap::After(
        "int r = ((uaerand() >> 4) & 7) + 1;",
        r#"
if(get_cycles()/CYCLE_UNIT < 150000)fprintf(stderr,"DF %llu motion %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(drv->mfmpos));
"#,
    ),
    Tap::After(
        "static void DISK_start(void)\n{",
        r#"
if(get_cycles()/CYCLE_UNIT < 150000)fprintf(stderr,"DF %llu start %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(floppy[0].mfmpos));
"#,
    ),
    Tap::After(
        "void DSKLEN(uae_u16 v, int hpos)\n{",
        r#"
if(get_cycles()/CYCLE_UNIT < 150000)fprintf(stderr,"DF %llu len %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(v));
"#,
    ),
    Tap::After(
        "static void disk_dmafinished(void)\n{",
        r#"
if(get_cycles()/CYCLE_UNIT < 150000)fprintf(stderr,"DF %llu end %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(dskpt));
"#,
    ),
];
const WIN_DISK_CUSTOM: &[Tap] = &[
    Tap::After(
        "void event_doint_delay_do_ext(uae_u32 v)\n{",
        r#"
if(get_cycles()/CYCLE_UNIT < 150000)fprintf(stderr,"DF %llu irq %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(v & ~intreq));
"#,
    ),
    Tap::After(
        "uaecptr *pt = disk_getpt(true);",
        r#"
if(get_cycles()/CYCLE_UNIT < 150000)fprintf(stderr,"DF %llu grant %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(nr));
"#,
    ),
    Tap::After(
        "if (dmal_emu_disk(r, r->dskdat & 3, (r->dskdat & 0x100) != 0, false)) {",
        r#"
if(get_cycles()/CYCLE_UNIT < 150000)fprintf(stderr,"DF %llu ram %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(pt));
"#,
    ),
];
const WIN_BOOT_CIA: &[Tap] = &[
    Tap::After(
        "static void CIA_tod_handler(int hoffset, int num, bool delayedevent)\n{",
        r#"
 fprintf(stderr,"BOOT %llu sync %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(num));"#,
    ),
    Tap::After(
        "cia[num].sdr = code;",
        r#"
 fprintf(stderr,"BOOT %llu key %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(code));"#,
    ),
    Tap::After(
        "safe_interrupt_set(IRQ_SOURCE_CIA, 0, (data & 0x2000) != 0);",
        r#"
 fprintf(stderr,"BOOT %llu irq %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(cia[0].icr1));"#,
    ),
];
const WIN_KEYBOARD_MCU_KEYBOARD_MCU_6500_1: &[Tap] = &[
    Tap::After(
        "rom_loaded = true;",
        r#"
if (true) fprintf(stderr,"KT %llu load %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(currprefs.keyboard_mode));
"#,
    ),
    Tap::After(
        "if ((mcu_io[0] & 0x02) != (vv & 0x02)) {",
        r#"
if (true) fprintf(stderr,"KT %llu edge %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(vv & 3));
"#,
    ),
    Tap::After(
        "kbhandshake = handshake;",
        r#"
if (hs != handshake) fprintf(stderr,"KT %llu ack %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(handshake));
"#,
    ),
];
const WIN_KEYBOARD_MCU_CIA: &[Tap] = &[
    Tap::After(
        "cia[num].sdr = code;",
        r#"
if (true) fprintf(stderr,"KT %llu sdr %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(code));
"#,
    ),
    Tap::After(
        "static void ICRIRQ(uae_u32 data)\n{",
        r#"
if (data == 8) fprintf(stderr,"KT %llu irq %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(data));
"#,
    ),
];
const WIN_KEYBOARD_MCU_CUSTOM: &[Tap] = &[Tap::After(
    "void event_doint_delay_do_ext(uae_u32 v)\n{",
    r#"
if (v == 8) fprintf(stderr,"KT %llu ext %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(v));
"#,
)];
const WIN_BLOCKS_DISK: &[Tap] = &[Tap::After(
    "static void DISK_start(void)\n{",
    r#"
if (getenv("RUMIGA_DISK_LOG")) { static FILE *sink; if(!sink) sink=fopen(getenv("RUMIGA_DISK_LOG"),"a"); if(!sink) abort(); fprintf(sink,"START %llu %d %d %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),floppy[0].cyl*2+side,dsklength,dskpt); fflush(sink); }
"#,
)];
const WIN_BLOCKS_CUSTOM: &[Tap] = &[Tap::After(
    "if (dmal_emu_disk(r, r->dskdat & 3, (r->dskdat & 0x100) != 0, false)) {",
    r#"
if (getenv("RUMIGA_DISK_LOG")) { static FILE *sink; if(!sink) sink=fopen(getenv("RUMIGA_DISK_LOG"),"a"); if(!sink) abort(); fprintf(sink,"RAM %llu %x %04x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),pt,(unsigned)last_custom_value & 65535); fflush(sink); }
"#,
)];
const WIN_INTERRUPTS_CIA: &[Tap] = &[
    Tap::After(
        "static void cia_wait_post(int cianummask, uaecptr addr, uae_u32 value, bool rw)\n{",
        r#"
if (get_cycles()/CYCLE_UNIT < 1800) fprintf(stderr, "M3 %llu bus %x\n", (unsigned long long)(get_cycles()*8/CYCLE_UNIT), (unsigned)(acc_mode() ? addr : 0));
"#,
    ),
    Tap::After(
        "static void ICRIRQ(uae_u32 data)\n{",
        r#"
if (get_cycles()/CYCLE_UNIT < 1800) fprintf(stderr, "M3 %llu irq %x\n", (unsigned long long)(get_cycles()*8/CYCLE_UNIT), (unsigned)(data));
"#,
    ),
    Tap::After(
        "c->icr2 |= tn ? ICR_B : ICR_A;",
        r#"
if (get_cycles()/CYCLE_UNIT < 1800) fprintf(stderr, "M3 %llu terminal %x\n", (unsigned long long)(get_cycles()*8/CYCLE_UNIT), (unsigned)(1 << tn));
"#,
    ),
];
const WIN_PORTS_CIA: &[Tap] = &[Tap::After(
    "static void check_keyboard(void)\n{",
    r#"
    static bool posted = false;
    if (!posted && getenv("RUMIGA_KEYPAIR")) {
        posted = true;
        if (!record_key_direct(0x40, true) || !record_key_direct(0x41, true)) abort();
    }
"#,
)];

pub fn fs(suite: &str, unit: &str) -> &'static [Tap] {
    match (suite, unit) {
        ("copper", "custom") => FS_COPPER_CUSTOM,
        ("bitplanes", "custom") => FS_BITPLANES_CUSTOM,
        ("blitter", "blitter") => FS_BLITTER_BLITTER,
        ("sprites", "custom") => FS_SPRITES_CUSTOM,
        ("disk", "disk") => FS_DISK_DISK,
        ("disk", "custom") => FS_DISK_CUSTOM,
        ("blocks", "disk") => FS_BLOCKS_DISK,
        ("blocks", "custom") => FS_BLOCKS_CUSTOM,
        ("ports", "cia") => FS_PORTS_CIA,
        ("denise", "custom") => FS_DENISE_CUSTOM,
        _ => &[],
    }
}
const FS_COPPER_CUSTOM: &[Tap] = &[Tap::After(
    "static int custom_wput_copper (int hpos, uaecptr addr, uae_u32 value, int noget)\n{",
    r#"
    if (getenv("RUMIGA_DMA_LOG")) {
        FILE *sink = fopen(getenv("RUMIGA_DMA_LOG"), "a");
        if (!sink) abort();
        fprintf(sink,"DMA %llu move %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(((addr & 0x1fe)<<16)|value));
        fclose(sink);
    }
"#,
)];
const FS_BITPLANES_CUSTOM: &[Tap] = &[
    Tap::After(
        "fetched[nr] = chipmem_wget_indirect (p);",
        r#"
        if (getenv("RUMIGA_DMA_LOG")) {
            FILE *sink = fopen(getenv("RUMIGA_DMA_LOG"), "a");
            if (!sink) abort();
            fprintf(sink,"DMA %llu fetch %x %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(nr+1),(unsigned)(p & 0x7fffe),(unsigned)fetched[nr]);
            fclose(sink);
        }
"#,
    ),
    Tap::After(
        "fetchval = do_get_mem_word (real_pt);",
        r#"
        if (getenv("RUMIGA_DMA_LOG")) {
            FILE *sink = fopen(getenv("RUMIGA_DMA_LOG"), "a");
            if (!sink) abort();
            fprintf(sink,"DMA %llu fetch %x %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(plane+1),(unsigned)((bplpt[plane] - 2 * (nwords + 1)) & 0x7fffe),(unsigned)fetchval);
            fclose(sink);
        }
"#,
    ),
];
const FS_BLITTER_BLITTER: &[Tap] = &[
    Tap::After(
        "void do_blitter (int hpos, int copper)\n{",
        r#"
        if (getenv("RUMIGA_DMA_LOG")) {
            FILE *sink = fopen(getenv("RUMIGA_DMA_LOG"), "a");
            if (!sink) abort();
            fprintf(sink,"DMA %llu start %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)bltapt,(unsigned)copper);
            fclose(sink);
        }
"#,
    ),
    Tap::After(
        "static void do_blitter2 (int hpos, int copper)\n{",
        r#"
        if (getenv("RUMIGA_DMA_LOG")) {
            FILE *sink = fopen(getenv("RUMIGA_DMA_LOG"), "a");
            if (!sink) abort();
            fprintf(sink,"DMA %llu init %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)bltapt,(unsigned)copper);
            fclose(sink);
        }
"#,
    ),
    Tap::After(
        "addr = bltapt;",
        r#"
        if (getenv("RUMIGA_DMA_LOG")) {
            FILE *sink = fopen(getenv("RUMIGA_DMA_LOG"), "a");
            if (!sink) abort();
            fprintf(sink,"DMA %llu A %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)addr,(unsigned)dat);
            fclose(sink);
        }
"#,
    ),
    Tap::After(
        "chipmem_wput_indirect (addr, w);",
        r#"
        if (getenv("RUMIGA_DMA_LOG")) {
            FILE *sink = fopen(getenv("RUMIGA_DMA_LOG"), "a");
            if (!sink) abort();
            fprintf(sink,"DMA %llu D %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)addr,(unsigned)w);
            fclose(sink);
        }
"#,
    ),
    Tap::After(
        "chipmem_wput_indirect (bltdpt, blt_info.bltddat);",
        r#"
        if (getenv("RUMIGA_DMA_LOG")) {
            FILE *sink = fopen(getenv("RUMIGA_DMA_LOG"), "a");
            if (!sink) abort();
            fprintf(sink,"DMA %llu D %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)bltdpt,(unsigned)blt_info.bltddat);
            fclose(sink);
        }
"#,
    ),
];
const FS_SPRITES_CUSTOM: &[Tap] = &[Tap::After(
    "data = last_custom_value1 = chipmem_wget_indirect (s->pt);",
    r#"
        if (getenv("RUMIGA_DMA_LOG")) {
            FILE *sink = fopen(getenv("RUMIGA_DMA_LOG"), "a");
            if (!sink) abort();
            unsigned reg = 0x140 + (s-spr)*8 + mode*4 + cycle*2;
            fprintf(sink,"DMA %llu fetch %x %x %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),reg,(unsigned)(s->pt&0x7fffe),(unsigned)data);
            fclose(sink);
        }
"#,
)];
const FS_DISK_DISK: &[Tap] = &[
    Tap::After(
        "int r = ((uaerand () >> 4) & 7) + 1;",
        r#"
if (get_cycles() && getenv("RUMIGA_DISK_LOG")) { FILE *sink=fopen(getenv("RUMIGA_DISK_LOG"),"a"); if (!sink) abort(); fprintf(sink,"DF %llu motion %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(drv->mfmpos)); fclose(sink); }
"#,
    ),
    Tap::After(
        "static void DISK_start (void)\n{",
        r#"
if (get_cycles() && getenv("RUMIGA_DISK_LOG")) { FILE *sink=fopen(getenv("RUMIGA_DISK_LOG"),"a"); if (!sink) abort(); fprintf(sink,"DF %llu start %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(floppy[0].mfmpos)); fclose(sink); }
"#,
    ),
    Tap::After(
        "void DSKLEN (uae_u16 v, int hpos)\n{",
        r#"
if (get_cycles() && getenv("RUMIGA_DISK_LOG")) { FILE *sink=fopen(getenv("RUMIGA_DISK_LOG"),"a"); if (!sink) abort(); fprintf(sink,"DF %llu len %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(v)); fclose(sink); }
"#,
    ),
];
const FS_DISK_CUSTOM: &[Tap] = &[
    Tap::After(
        "DSKDAT (dat);",
        r#"
if (get_cycles() && getenv("RUMIGA_DISK_LOG")) { FILE *sink=fopen(getenv("RUMIGA_DISK_LOG"),"a"); if (!sink) abort(); fprintf(sink,"DF %llu ram %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(pt)); fclose(sink); }
"#,
    ),
    Tap::After(
        "chipmem_wput_indirect (pt, dat);",
        r#"
if (get_cycles() && getenv("RUMIGA_DISK_LOG")) { FILE *sink=fopen(getenv("RUMIGA_DISK_LOG"),"a"); if (!sink) abort(); fprintf(sink,"DF %llu ram %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),(unsigned)(pt)); fclose(sink); }
"#,
    ),
];
const FS_BLOCKS_DISK: &[Tap] = &[Tap::After(
    "static void DISK_start (void)\n{",
    r#"
if (getenv("RUMIGA_DISK_LOG")) { static FILE *sink; if(!sink) sink=fopen(getenv("RUMIGA_DISK_LOG"),"a"); if(!sink) abort(); fprintf(sink,"START %llu %d %d %x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),floppy[0].cyl*2+side,dsklength,dskpt); fflush(sink); }
"#,
)];
const FS_BLOCKS_CUSTOM: &[Tap] = &[Tap::After(
    "chipmem_wput_indirect (pt, dat);",
    r#"
if (getenv("RUMIGA_DISK_LOG")) { static FILE *sink; if(!sink) sink=fopen(getenv("RUMIGA_DISK_LOG"),"a"); if(!sink) abort(); fprintf(sink,"RAM %llu %x %04x\n",(unsigned long long)(get_cycles()*8/CYCLE_UNIT),pt,(unsigned)dat); fflush(sink); }
"#,
)];
const FS_PORTS_CIA: &[Tap] = &[Tap::After(
    "static void check_keyboard(void)\n{",
    r#"
    static bool posted = false;
    if (!posted && getenv("RUMIGA_KEYPAIR")) {
        posted = true;
        if (!record_key_direct(0x40) || !record_key_direct(0x41)) abort();
    }
"#,
)];
const FS_DENISE_CUSTOM: &[Tap] = &[Tap::Before(
    "bool frameok = framewait ();",
    "extern void rumiga_pixels(unsigned int);\n    rumiga_pixels(g_uae_vsync_counter);\n    ",
)];
