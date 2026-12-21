// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use super::*;
use rumiga_core::{emulator::Emulator, memory::MemoryConfig};

#[test]
fn v1_stock_image_has_a_stable_wire_layout() {
    let image = encode_state(Emulator::new(MemoryConfig::a500()).suspend().state()).unwrap();
    let (body, crc) = image.split_last_chunk::<4>().unwrap();
    assert_eq!(&body[..10], b"RUMIGAST\x01\x00");
    assert_eq!(u32::from_le_bytes(*crc), 3_056_012_059);
}

#[test]
fn a_valid_checksum_does_not_replace_device_validation() {
    let mut machine = Emulator::new(MemoryConfig::a500());
    machine.memory.chip_ram.pop();
    let malformed = encode(machine.suspend().state()).unwrap();
    assert!(matches!(
        decode_state(&malformed),
        Err(StateError::InvalidState(rumiga_core::state::StateError(
            "memory configuration"
        )))
    ));
}

#[test]
fn the_payload_must_contain_exactly_one_machine() {
    let mut image = encode(Emulator::new(MemoryConfig::a500()).suspend().state()).unwrap();
    image.truncate(image.len() - CRC_SIZE);
    image.push(0xc0);
    let len = u32::try_from(image.len() - HEADER).unwrap();
    image[LENGTH_OFFSET..HEADER].copy_from_slice(&len.to_le_bytes());
    image.extend_from_slice(&crc32fast::hash(&image).to_le_bytes());
    assert_eq!(decode(&image).err(), Some(StateError::InvalidPayload));
}

#[test]
fn corrupted_or_incompatible_images_leave_the_original_resumable() {
    let stopped = Emulator::new(MemoryConfig::a500()).suspend();
    let mut image = encode_state(stopped.state()).unwrap();
    for size in [0, 7, 8, 9, 10, 13, 14, 17, image.len() - 1] {
        assert!(decode_state(&image[..size]).is_err());
    }
    image.push(0);
    assert!(matches!(decode_state(&image), Err(StateError::Damaged)));
    image.pop();
    image[99] ^= 0x80;
    assert!(matches!(decode_state(&image), Err(StateError::Damaged)));
    image[8] = 2;
    assert!(matches!(
        decode_state(&image),
        Err(StateError::UnsupportedVersion(2))
    ));
    image[0] = 0;
    assert!(matches!(
        decode_state(&image),
        Err(StateError::InvalidHeader)
    ));
    assert!(stopped.resume().memory.overlay);
}

// V1 values captured with the original codec at 232a5f6, using synthetic media.
#[test]
fn v1_populated_images_survive_restore_and_continued_execution() {
    use rumiga_core::{network::MacAddress, replay::InputRecorder};
    for (config, expected_crc) in [
        (MemoryConfig::a500(), 2_362_323_531_u32),
        (MemoryConfig::a1200(), 2_386_780_632_u32),
    ] {
        let mut machine = Emulator::new(config);
        machine.enable_a2065(MacAddress::A2065_COMPATIBLE_DEFAULT);
        let mut input = InputRecorder::new();
        input.mouse_move(0, 3, 5);
        input.key(3, 42, true);
        machine.attach_input_replay(input.finish().unwrap());
        machine.start_input_recording();
        machine.mouse_button(true, false);
        machine.insert_hdf(vec![3; 1024]);
        machine.insert_floppy(0, vec![7; 901_120]);
        machine.run_frame();
        machine.key_event(14, true);
        machine.mouse_move(21, 3);
        machine.cpu.fpr[4] = f64::from_bits(0x7ff8_0000_0000_1234);
        let paused = machine.suspend();
        let image = encode_state(paused.state()).unwrap();
        assert_eq!(
            image.split_last_chunk::<4>().unwrap().1,
            &expected_crc.to_le_bytes()
        );
        let loaded = decode_state(&image).unwrap();
        assert!(encode_state(loaded.state()).unwrap() == image);
        let mut restored = loaded.resume();
        let mut original = paused.resume();
        for _ in 0..3 {
            original.run_frame();
            restored.run_frame();
        }
        assert!(restored.replay_exhausted());
        assert!(
            encode_state(original.suspend().state()).unwrap()
                == encode_state(restored.suspend().state()).unwrap()
        );
    }
}
