// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Translate desktop commands at frame boundaries. The shared lifecycle is
//! a readout for the host. Only the controller can grant execution access.

use super::{
    ApiCommand, DesktopNetworkBackend, Emulator, Key, MachineController, SharedState,
    map_key_to_amiga, network_status_from_emulator,
};
use std::{collections::VecDeque, sync::Mutex};

/// Keep only the latest request per setting or drive during a long pause.
/// In particular, never accumulate an unbounded list of disk images.
fn supersedes(new: &ApiCommand, old: &ApiCommand) -> bool {
    use ApiCommand::{EjectFloppy, InsertFloppy};
    match (new, old) {
        (
            InsertFloppy { drive_idx: a, .. } | EjectFloppy { drive_idx: a },
            InsertFloppy { drive_idx: b, .. } | EjectFloppy { drive_idx: b },
        ) => a == b,
        _ => std::mem::discriminant(new) == std::mem::discriminant(old),
    }
}

pub fn process_commands(
    controller: &mut MachineController,
    deferred: &mut Vec<ApiCommand>,
    shared_state: &Mutex<SharedState>,
    network_backend: &mut DesktopNetworkBackend,
    floppy_paths: &mut [Option<String>; 4],
) {
    let mut commands = VecDeque::from(std::mem::take(
        &mut shared_state.lock().unwrap().pending_commands,
    ));
    if commands.is_empty() {
        return;
    }
    while let Some(command) = commands.pop_front() {
        match (command, controller.running_mut()) {
            (ApiCommand::Pause, _) => {
                controller.suspend();
            }
            (ApiCommand::Resume, _) => {
                if controller.resume().is_some() {
                    // Apply earlier requests before subsequent commands in this batch.
                    while let Some(change) = deferred.pop() {
                        commands.push_front(change);
                    }
                }
            }
            (change, None) => {
                deferred.retain(|old| !supersedes(&change, old));
                deferred.push(change);
            }
            (ApiCommand::Reset, Some(emulator)) => {
                emulator.cpu.reset(&mut emulator.memory);
            }
            (
                ApiCommand::InsertFloppy {
                    drive_idx,
                    path,
                    data,
                },
                Some(emulator),
            ) => {
                eprintln!("API: Inserting floppy {path} into DF{drive_idx}");
                emulator.insert_floppy(drive_idx, data);
                shared_state.lock().unwrap().floppy[drive_idx] = Some(path.clone());
                floppy_paths[drive_idx] = Some(path);
            }
            (ApiCommand::EjectFloppy { drive_idx }, Some(emulator)) => {
                eprintln!("API: Ejecting floppy from DF{drive_idx}");
                let _ = emulator.extract_floppy(drive_idx);
                shared_state.lock().unwrap().floppy[drive_idx] = None;
                floppy_paths[drive_idx] = None;
            }
            (ApiCommand::UpdateAudioSeparation { separation }, Some(emulator)) => {
                eprintln!("API: Updating audio separation to {separation}%");
                emulator.audio.apply_separation(separation);
                let mut s = shared_state.lock().unwrap();
                s.stereo_separation = separation;
            }
            (ApiCommand::UpdateFloppySpeed { percent }, Some(emulator)) => {
                eprintln!("API: Updating floppy speed to {percent}%");
                emulator.set_floppy_speed_percent(percent);
                let mut s = shared_state.lock().unwrap();
                s.floppy_speed_percent = percent;
            }
            (ApiCommand::UpdateNetwork { config }, Some(emulator)) => {
                eprintln!(
                    "API: Updating network backend to {}",
                    config.backend.as_str()
                );
                if let Err(e) = network_backend.configure(&config, emulator) {
                    eprintln!("API Error: Failed to update network backend: {e}");
                }
                let network_status = network_status_from_emulator(&config, emulator);
                let mut s = shared_state.lock().unwrap();
                s.network = config;
                s.network_status = network_status;
            }
        }
    }
    shared_state.lock().unwrap().lifecycle = controller.status();
}

/// Compare with the last keys sent to the guest. The window processes events
/// while paused, so individual release events may have expired by resume.
pub fn sync_keys(machine: &mut Emulator, previous: &mut Vec<Key>, current: Vec<Key>) {
    for &key in &current {
        if !previous.contains(&key)
            && let Some(code) = map_key_to_amiga(key)
        {
            machine.key_event(code, true);
        }
    }
    for &key in previous.iter() {
        if !current.contains(&key)
            && let Some(code) = map_key_to_amiga(key)
        {
            machine.key_event(code, false);
        }
    }
    *previous = current;
}
