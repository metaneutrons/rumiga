//! Interrupt edges decided by A500 photographs of the `vAmigaTS` `audtim` and
//! `dmatim` disks. See tools/conformance/cases/audio/README.md.
use rumiga_paula::{AudioLevel, Paula};
use rumiga_signals::AudioRequest;

const AUD0: u16 = 0x80;

fn clock(p: &mut Paula) {
    for _ in 0..8 {
        p.tick();
    }
    p.audio_clock();
}

fn level(p: &Paula) -> (i8, u8) {
    let AudioLevel { sample, volume } = p.audio_levels()[0];
    (sample, volume)
}

// The level 4 handler acknowledges 37 CCK after the Copper strobes AUD0DAT.
// audtim1 shows no second interrupt for period $12 and one from period $13.
fn requests_after_acknowledgement(period: u16, acknowledge: u32) -> u32 {
    let mut p = Paula::default();
    p.audio_period(0, period);
    p.audio_data(0, 0x1122);
    let mut raised = 0;
    for at in 1..=60 {
        let before = p.requests();
        clock(&mut p);
        raised += u32::from(p.requests() & !before & AUD0 != 0);
        assert!(at != 1 || raised == 0);
        assert!(at != 2 || raised == 1);
        if at == acknowledge {
            p.intreq(AUD0);
        }
    }
    raised
}

#[test]
fn a_late_acknowledgement_ends_direct_output_silently() {
    assert_eq!(requests_after_acknowledgement(0x12, 37), 1);
    assert_eq!(requests_after_acknowledgement(0x13, 37), 2);
}

// The word of period $12 ends at clock 37, which sees the request of clock 36.
#[test]
fn the_sequencer_sees_an_acknowledgement_one_clock_later() {
    assert_eq!(requests_after_acknowledgement(0x12, 36), 1);
    assert_eq!(requests_after_acknowledgement(0x12, 35), 2);
}

#[test]
fn dma_words_interrupt_two_clocks_after_the_strobe() {
    let mut p = Paula::default();
    p.audio_length(0, 2);
    p.audio_period(0, 4);
    p.audio_volume(0, 32);
    p.dmacon(0x8201);
    assert_eq!(p.audio_requests()[0], Some(AudioRequest::Reload));
    assert_eq!(p.audio_requests(), [None; 4]);
    p.audio_data(0, 0);
    clock(&mut p);
    assert_eq!(p.requests(), 0);
    clock(&mut p);
    assert_eq!(p.requests(), AUD0);
    p.intreq(AUD0);
    assert_eq!(p.audio_requests()[0], Some(AudioRequest::Next));
    // The second word starts the output and is the last of its block.
    p.audio_data(0, 0x7f80);
    clock(&mut p);
    assert_eq!(level(&p), (127, 32));
    assert_eq!(p.audio_requests()[0], None);
    clock(&mut p);
    assert_eq!(p.audio_requests()[0], Some(AudioRequest::Reload));
    p.audio_data(0, 0x0102);
    for _ in 0..3 {
        clock(&mut p);
    }
    assert_eq!(level(&p), (-128, 32));
    assert_eq!(p.requests(), 0);
    for _ in 0..4 {
        clock(&mut p);
    }
    assert_eq!(level(&p), (1, 32));
    assert_eq!(p.requests(), 0);
    clock(&mut p);
    assert_eq!(p.requests(), AUD0);
    // A disabled channel finishes its word. The unserved request stops it.
    p.dmacon(1);
    for _ in 0..40 {
        clock(&mut p);
    }
    assert_eq!(level(&p), (2, 32));
    // Only the request made before the change is still latched.
    assert_eq!(p.audio_requests()[0], Some(AudioRequest::Next));
    assert_eq!(p.audio_requests(), [None; 4]);
}

#[test]
fn disabled_channels_drop_a_pending_first_word() {
    let mut p = Paula::default();
    p.audio_length(0, 1);
    p.dmacon(0x8201);
    p.dmacon(1);
    p.dmacon(0x8001);
    p.audio_data(0, 0x1122);
    clock(&mut p);
    p.dmacon(0x200);
    for _ in 0..4 {
        clock(&mut p);
    }
    assert_eq!(level(&p), (0, 0));
}
