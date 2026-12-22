// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

use super::*;
use crate::{
    MediaStore,
    slots::Slot,
    tests::{default_shared_state, default_test_args},
};
use rumiga_api::MachineLifecycle;

fn with_session(test: impl FnOnce(&mut DesktopSession<'_>)) {
    let args = default_test_args();
    let shared = Mutex::new(default_shared_state());
    let config = MemoryConfig::a500();
    let mut rom = vec![0; 256 * 1024];
    rom[..12].copy_from_slice(&[0, 4, 0, 0, 0, 0xfc, 0, 8, 0x52, 0x80, 0x60, 0xfc]);
    let mut controller = MachineController::new();
    controller.start(config.clone()).unwrap().load_rom(&rom);
    let mut session = DesktopSession::new(
        controller,
        DesktopNetworkBackend::new(),
        &shared,
        &config,
        &rom,
        &args,
    );
    test(&mut session);
}

fn batch(
    session: &mut DesktopSession<'_>,
    requests: impl IntoIterator<Item = (ApiCommand, StatusCode)>,
) -> bool {
    let (sender, mut receiver) = mpsc::channel(16);
    let responses: Vec<_> = requests
        .into_iter()
        .map(|(command, expected)| {
            let (reply, result) = oneshot::channel();
            sender.try_send(Request { command, reply }).unwrap();
            (result, expected)
        })
        .collect();
    let stopped = session.process_commands(&mut receiver);
    for (mut result, expected) in responses {
        let (status, axum::Json(body)) = result.try_recv().unwrap();
        assert_eq!(status, expected, "{body}");
        assert_eq!(body["success"], status.is_success());
    }
    let shared = session.shared.lock().unwrap();
    assert_eq!(shared.lifecycle, session.controller.status());
    assert_eq!(
        shared.status().running,
        shared.lifecycle == MachineStatus::Running
    );
    stopped
}

fn insert(drive_idx: usize, path: &str, byte: u8) -> ApiCommand {
    ApiCommand::InsertFloppy {
        drive_idx,
        path: path.to_owned(),
        data: vec![byte; 16],
    }
}

#[test]
fn paused_desktop_defers_mutations_until_resume_in_command_order() {
    with_session(|s| {
        s.controller.running_mut().unwrap().cpu.pc = 0x1000;
        batch(
            s,
            [
                (ApiCommand::Pause, StatusCode::OK),
                (ApiCommand::Reset, StatusCode::ACCEPTED),
                (insert(0, "1.adf", 1), StatusCode::ACCEPTED),
                (insert(1, "2.adf", 2), StatusCode::ACCEPTED),
                (insert(0, "3.adf", 3), StatusCode::ACCEPTED),
                (ApiCommand::Pause, StatusCode::OK),
            ],
        );
        let status = s.shared.lock().unwrap().status();
        assert_eq!(status.lifecycle, MachineLifecycle::Suspended);
        assert_eq!(status.fps.to_bits(), 0.0_f32.to_bits());
        assert_eq!(s.deferred.len(), 3);
        assert!(s.shared.lock().unwrap().floppy.iter().all(Option::is_none));
        let frozen = s.controller.suspended().unwrap().state();
        assert_eq!(frozen.cpu.pc, 0x1000);
        assert!(frozen.floppy.drives[0].data.is_none());
        batch(
            s,
            [
                (ApiCommand::Resume, StatusCode::OK),
                (insert(1, "4.adf", 4), StatusCode::OK),
                (ApiCommand::Pause, StatusCode::OK),
            ],
        );
        assert!(s.deferred.is_empty());
        let paths = s.shared.lock().unwrap().floppy_names();
        assert_eq!(paths[0].as_deref(), Some("3.adf"));
        assert_eq!(paths[1].as_deref(), Some("4.adf"));
        let frozen = s.controller.suspended().unwrap().state();
        assert_ne!(frozen.cpu.pc, 0x1000);
        assert_eq!(frozen.frames_run, 0);
        batch(
            s,
            [
                (ApiCommand::Resume, StatusCode::OK),
                (ApiCommand::Resume, StatusCode::OK),
            ],
        );
        assert_eq!(
            s.controller.running_mut().unwrap().extract_floppy(1),
            Some(vec![4; 16])
        );
    });
}

#[test]
fn start_is_a_cold_boot_and_failed_transitions_preserve_the_session() {
    with_session(|s| {
        let machine = s.controller.running_mut().unwrap();
        machine.memory.chip_ram[7] = 42;
        machine.run_frame();
        batch(
            s,
            [
                (ApiCommand::Start, StatusCode::CONFLICT),
                (ApiCommand::Pause, StatusCode::OK),
                (ApiCommand::Start, StatusCode::CONFLICT),
                (insert(0, "queued.adf", 1), StatusCode::ACCEPTED),
            ],
        );
        assert_eq!(
            s.controller.suspended().unwrap().state().memory.chip_ram[7],
            42
        );
        assert!(batch(
            s,
            [
                (ApiCommand::Stop, StatusCode::OK),
                (ApiCommand::Stop, StatusCode::CONFLICT),
                (ApiCommand::Reset, StatusCode::CONFLICT),
                (ApiCommand::Resume, StatusCode::CONFLICT),
                (ApiCommand::Pause, StatusCode::CONFLICT),
            ]
        ));
        assert_eq!(
            s.shared.lock().unwrap().status().lifecycle,
            MachineLifecycle::Stopped
        );
        assert_eq!(s.shared.lock().unwrap().screenshot, [] as [u32; 0]);
        assert!(s.deferred.is_empty());
        batch(s, [(ApiCommand::Start, StatusCode::OK)]);
        let fresh = s.controller.running_mut().unwrap();
        assert_eq!(fresh.cpu.pc, 0xfc_0008);
        assert_eq!(fresh.frames_run(), 0);
        assert_eq!(fresh.total_cycles, 0);
        assert_eq!(fresh.memory.chip_ram[7], 0);
        assert!(fresh.extract_floppy(0).is_none());
        fresh.step_instruction();
        assert_eq!(fresh.cpu.dar[0], 1);
        assert!(batch(
            s,
            [
                (ApiCommand::Stop, StatusCode::OK),
                (ApiCommand::Start, StatusCode::OK)
            ]
        ));
        assert_eq!(s.controller.running_mut().unwrap().cpu.pc, 0xfc_0008);
    });
}

#[test]
fn writeback_precedes_replacement_ejection_and_cold_boot() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.adf");
    let b = dir.path().join("b.adf");
    with_session(|s| {
        batch(s, [(insert(0, a.to_str().unwrap(), 1), StatusCode::OK)]);
        s.controller.running_mut().unwrap().floppy.drives[0].dirty = true;
        batch(s, [(insert(0, b.to_str().unwrap(), 2), StatusCode::OK)]);
        assert_eq!(fs::read(&a).unwrap(), [1; 16]);
        let drive = &mut s.controller.running_mut().unwrap().floppy.drives[0];
        assert!(!drive.dirty);
        drive.dirty = true;
        batch(
            s,
            [
                (ApiCommand::Stop, StatusCode::OK),
                (ApiCommand::Start, StatusCode::OK),
            ],
        );
        assert_eq!(
            s.controller.running_mut().unwrap().extract_floppy(0),
            Some(vec![2; 16])
        );
        let drive = &mut s.controller.running_mut().unwrap().floppy.drives[0];
        drive.data.as_mut().unwrap()[7] = 55;
        drive.dirty = true;
        batch(
            s,
            [(ApiCommand::EjectFloppy { drive_idx: 0 }, StatusCode::OK)],
        );
        assert_eq!(fs::read(&b).unwrap()[7], 55);
        assert!(s.shared.lock().unwrap().floppy[0].is_none());
        assert!(
            s.controller
                .running_mut()
                .unwrap()
                .extract_floppy(0)
                .is_none()
        );
    });
}

#[test]
fn failed_writeback_preserves_media_and_failed_start_stays_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing/disk.adf");
    with_session(|s| {
        batch(s, [(insert(0, path.to_str().unwrap(), 7), StatusCode::OK)]);
        s.controller.running_mut().unwrap().floppy.drives[0].dirty = true;
        batch(
            s,
            [
                (
                    ApiCommand::EjectFloppy { drive_idx: 0 },
                    StatusCode::INTERNAL_SERVER_ERROR,
                ),
                (insert(0, "new.adf", 8), StatusCode::INTERNAL_SERVER_ERROR),
                (ApiCommand::Stop, StatusCode::INTERNAL_SERVER_ERROR),
            ],
        );
        assert!(s.controller.running_mut().unwrap().floppy_dirty(0));
        batch(
            s,
            [
                (ApiCommand::Pause, StatusCode::OK),
                (ApiCommand::Stop, StatusCode::INTERNAL_SERVER_ERROR),
            ],
        );
        let frozen = s.controller.suspended().unwrap().state();
        assert_eq!(
            frozen.floppy.drives[0].data.as_deref(),
            Some([7; 16].as_slice())
        );
        assert_eq!(
            s.shared.lock().unwrap().floppy_names()[0].as_deref(),
            path.to_str()
        );
        fs::create_dir(path.parent().unwrap()).unwrap();
        batch(s, [(ApiCommand::Stop, StatusCode::OK)]);
        fs::remove_file(path).unwrap();
        batch(s, [(ApiCommand::Start, StatusCode::INTERNAL_SERVER_ERROR)]);
        assert_eq!(s.controller.status(), MachineStatus::Stopped);
        batch(
            s,
            [
                (ApiCommand::EjectFloppy { drive_idx: 0 }, StatusCode::OK),
                (ApiCommand::Start, StatusCode::OK),
            ],
        );
    });
}

fn save(store: &MediaStore, name: &str, overwrite: bool) -> ApiCommand {
    ApiCommand::SaveState {
        slot: Slot::new(store, name).unwrap(),
        overwrite,
    }
}

fn load(store: &MediaStore, name: &str) -> ApiCommand {
    ApiCommand::LoadState(Slot::new(store, name).unwrap())
}

#[test]
fn save_preserves_lifecycle_and_restore_republishes_exact_frame_without_execution() {
    let dir = tempfile::tempdir().unwrap();
    let store = MediaStore::new(dir.path(), 1024).unwrap();
    let path = dir.path().join("first.rumiga-state");
    with_session(|s| {
        let machine = s.controller.running_mut().unwrap();
        machine.run_frame();
        machine.memory.chip_ram[7] = 77;
        machine.framebuffer[15] = 0xffff;
        machine.set_floppy_speed_percent(400);
        machine.audio.apply_separation(60);
        let cycles = machine.total_cycles;
        batch(s, [(save(&store, "first", false), StatusCode::OK)]);
        assert_eq!(s.controller.running_mut().unwrap().total_cycles, cycles);
        let original = fs::read(&path).unwrap();
        s.controller.running_mut().unwrap().memory.chip_ram[7] = 88;
        batch(
            s,
            [
                (save(&store, "first", false), StatusCode::CONFLICT),
                (ApiCommand::Pause, StatusCode::OK),
                (ApiCommand::Reset, StatusCode::ACCEPTED),
                (save(&store, "later", false), StatusCode::OK),
            ],
        );
        assert_eq!(s.controller.status(), MachineStatus::Suspended);
        assert_eq!(s.deferred.len(), 1);
        assert!(fs::read(&path).unwrap() == original);
        assert!(batch(s, [(load(&store, "first"), StatusCode::OK)]));
        assert!(s.deferred.is_empty());
        assert!(s.restored_frame.is_some());
        let frozen = s.controller.suspended().unwrap().state();
        assert_eq!(frozen.memory.chip_ram[7], 77);
        assert_eq!(frozen.total_cycles, cycles);
        assert_eq!(frozen.frames_run, 1);
        {
            let shared = s.shared.lock().unwrap();
            assert_eq!(shared.native_screenshot[15], 0xffff_ffff);
            assert_eq!(shared.floppy_speed_percent, 400);
            assert_eq!(shared.stereo_separation, 60);
        }
        batch(s, [(save(&store, "later", true), StatusCode::OK)]);
        assert!(original == fs::read(dir.path().join("later.rumiga-state")).unwrap());
        batch(
            s,
            [
                (ApiCommand::Stop, StatusCode::OK),
                (save(&store, "empty", false), StatusCode::CONFLICT),
                (load(&store, "later"), StatusCode::OK),
            ],
        );
        assert_eq!(s.controller.status(), MachineStatus::Suspended);
        batch(s, [(ApiCommand::Resume, StatusCode::OK)]);
        assert_eq!(s.controller.running_mut().unwrap().total_cycles, cycles);
    });
}

#[test]
fn load_errors_preserve_the_old_session_and_pending_commands() {
    let dir = tempfile::tempdir().unwrap();
    let store = MediaStore::new(dir.path(), 1024).unwrap();
    fs::write(dir.path().join("bad.rumiga-state"), b"broken").unwrap();
    rumiga_desktop::save_state(
        &dir.path().join("other.rumiga-state"),
        &Emulator::new(MemoryConfig::a1200()).suspend(),
    )
    .unwrap();
    with_session(|s| {
        let machine = s.controller.running_mut().unwrap();
        machine.memory.chip_ram[7] = 77;
        let ram = machine.memory.chip_ram.as_ptr();
        batch(
            s,
            [
                (load(&store, "missing"), StatusCode::NOT_FOUND),
                (load(&store, "bad"), StatusCode::UNPROCESSABLE_ENTITY),
                (load(&store, "other"), StatusCode::CONFLICT),
            ],
        );
        assert_eq!(
            s.controller.running_mut().unwrap().memory.chip_ram.as_ptr(),
            ram
        );
        let disk = dir.path().join("missing/drive.adf");
        batch(
            s,
            [
                (save(&store, "good", false), StatusCode::OK),
                (insert(0, disk.to_str().unwrap(), 1), StatusCode::OK),
            ],
        );
        s.controller.running_mut().unwrap().floppy.drives[0].dirty = true;
        assert!(!batch(
            s,
            [(load(&store, "good"), StatusCode::INTERNAL_SERVER_ERROR)]
        ));
        assert_eq!(s.controller.status(), MachineStatus::Running);
        assert!(!batch(
            s,
            [
                (ApiCommand::Pause, StatusCode::OK),
                (ApiCommand::Reset, StatusCode::ACCEPTED),
                (load(&store, "good"), StatusCode::INTERNAL_SERVER_ERROR),
            ]
        ));
        assert_eq!(s.deferred.len(), 1);
        let frozen = s.controller.suspended().unwrap().state();
        assert_eq!(frozen.memory.chip_ram[7], 77);
        assert_eq!(frozen.memory.chip_ram.as_ptr(), ram);
        assert!(frozen.floppy.drives[0].dirty);
    });
}

#[test]
fn restored_dirty_images_never_write_back_to_original_or_unrelated_paths() {
    let dir = tempfile::tempdir().unwrap();
    let store = MediaStore::new(dir.path(), 1024).unwrap();
    let a = dir.path().join("a.adf");
    let b = dir.path().join("b.adf");
    fs::write(&b, [3; 16]).unwrap();
    with_session(|s| {
        batch(s, [(insert(0, a.to_str().unwrap(), 1), StatusCode::OK)]);
        let machine = s.controller.running_mut().unwrap();
        machine.floppy.drives[0].dirty = true;
        machine.insert_hdf(vec![4; 512]);
        machine.memory.ide.borrow_mut().hdf_dirty = true;
        batch(
            s,
            [
                (save(&store, "disk", false), StatusCode::OK),
                (insert(0, b.to_str().unwrap(), 3), StatusCode::OK),
                (load(&store, "disk"), StatusCode::OK),
                (load(&store, "disk"), StatusCode::OK),
                (ApiCommand::Resume, StatusCode::OK),
            ],
        );
        let machine = s.controller.running_mut().unwrap();
        assert_eq!(machine.extract_floppy(0), Some(vec![1; 16]));
        assert!(machine.floppy_dirty(0));
        assert!(machine.hdf_dirty());
        machine.floppy.drives[0].data.as_mut().unwrap()[7] = 22;
        batch(
            s,
            [
                (ApiCommand::EjectFloppy { drive_idx: 0 }, StatusCode::OK),
                (ApiCommand::Stop, StatusCode::OK),
                (ApiCommand::Start, StatusCode::OK),
            ],
        );
        assert_eq!(fs::read(a).unwrap(), [1; 16]);
        assert_eq!(fs::read(b).unwrap(), [3; 16]);
        assert_eq!(
            s.controller.running_mut().unwrap().extract_floppy(0),
            Some(vec![3; 16])
        );
    });
}
