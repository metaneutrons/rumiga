// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! Translate desktop commands at frame boundaries. The shared lifecycle is
//! a readout for the host. Only the controller can grant execution access.

use super::{
    ApiCommand, ApiJsonResponse, CaptureFrame, DesktopNetworkBackend, Emulator, FileTraceSink,
    InputRecording, Key, LaunchArgs, MachineController, MachineStatus, MemoryConfig, MountedDisk,
    SharedState, StatusCode, api_error_response, api_model_from_name, api_ok_response,
    flush_dirty_media, flush_drive, map_key_to_amiga, network_status_from_emulator,
    report_keyboard, save_recording, write_hdf_snapshot_if_requested,
};
use std::{collections::VecDeque, fs, path::Path, sync::Mutex};
use tokio::sync::{mpsc, oneshot};

pub struct Request {
    pub command: ApiCommand,
    pub reply: oneshot::Sender<ApiJsonResponse>,
}

pub struct DesktopSession<'a> {
    pub controller: MachineController,
    pub network: DesktopNetworkBackend,
    shared: &'a Mutex<SharedState>,
    config: &'a MemoryConfig,
    rom: &'a [u8],
    launch: &'a LaunchArgs,
    outputs: LaunchArgs,
    deferred: VecDeque<ApiCommand>,
    cold_floppies: Option<[Option<MountedDisk>; 4]>,
    pub restored_frame: Option<CaptureFrame>,
}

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

impl SharedState {
    // PUT may update runtime settings. Paths and disk write permissions
    // must come from the launcher or a validated media request.
    fn accepts_config(&self, config: &rumiga_api::MachineConfig) -> bool {
        config.rom_file == self.rom_file
            && config.floppy == self.floppy_names()
            && config.hdf_path == self.hdf_path
            && config.hdf_write_policy == self.hdf_write_policy
            && config.model == api_model_from_name(&self.model)
            && config.chip_ram_kb == self.chip_ram_kb
            && config.slow_ram_kb == self.slow_ram_kb
            && config.fast_ram_kb == self.fast_ram_kb
    }
}

impl<'a> DesktopSession<'a> {
    pub fn new(
        controller: MachineController,
        network: DesktopNetworkBackend,
        shared: &'a Mutex<SharedState>,
        config: &'a MemoryConfig,
        rom: &'a [u8],
        launch: &'a LaunchArgs,
    ) -> Self {
        Self {
            controller,
            network,
            shared,
            config,
            rom,
            launch,
            outputs: launch.clone(),
            deferred: VecDeque::new(),
            cold_floppies: None,
            restored_frame: None,
        }
    }

    /// Return whether the window must discard the previous session's input
    /// and presentation history, even if a start followed in the same batch.
    pub fn process_commands(&mut self, requests: &mut mpsc::Receiver<Request>) -> bool {
        let mut replaced = false;
        // Leave arrivals during a batch for the next frame.
        for _ in 0..requests.len() {
            let Ok(Request { command, reply }) = requests.try_recv() else {
                break;
            };
            let previous = self.controller.status();
            let loading = matches!(command, ApiCommand::LoadState(_));
            let response = self.dispatch(command);
            let current = self.controller.status();
            replaced |= (previous != MachineStatus::Stopped && current == MachineStatus::Stopped)
                || (loading && response.0.is_success());
            self.shared.lock().unwrap().lifecycle = current;
            let _ = reply.send(response);
        }
        replaced
    }

    fn dispatch(&mut self, command: ApiCommand) -> ApiJsonResponse {
        use MachineStatus::{Running, Stopped, Suspended};
        if let ApiCommand::Configure(config) = &command
            && !self.shared.lock().unwrap().accepts_config(config)
        {
            return api_error_response(
                StatusCode::CONFLICT,
                "launch_config_required",
                "Set hardware, ROM and HDF at launch. Use the floppy endpoints for disk changes.",
            );
        }
        let result = match (command, self.controller.status()) {
            (ApiCommand::SaveState { slot, overwrite }, _) => return self.save(&slot, overwrite),
            (ApiCommand::LoadState(slot), _) => return self.load(&slot),
            (ApiCommand::Start, Stopped) => self.start(),
            (ApiCommand::Stop, Running | Suspended) => self.stop(),
            (ApiCommand::Start | ApiCommand::Stop, _)
            | (ApiCommand::Pause | ApiCommand::Resume | ApiCommand::Reset, Stopped) => {
                return api_error_response(
                    StatusCode::CONFLICT,
                    "invalid_machine_state",
                    "Command is not valid in the current machine state",
                );
            }
            (ApiCommand::Pause, _) => {
                self.controller.suspend();
                Ok(())
            }
            (ApiCommand::Resume, _) => self.resume(),
            (change, Suspended) => {
                self.deferred.retain(|old| !supersedes(&change, old));
                self.deferred.push_back(change);
                let (_, body) = api_ok_response(());
                return (StatusCode::ACCEPTED, body);
            }
            (change, _) => self.apply(change),
        };
        match result {
            Ok(()) => api_ok_response(()),
            Err(error) => {
                eprintln!("Machine command failed: {error}");
                api_error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "machine_operation_failed",
                    "Machine operation failed. Check the desktop log.",
                )
            }
        }
    }

    fn resume(&mut self) -> Result<(), String> {
        self.controller.resume();
        while let Some(command) = self.deferred.pop_front() {
            if let Err(error) = self.apply(command) {
                self.controller.suspend();
                return Err(error);
            }
        }
        Ok(())
    }

    fn apply(&mut self, command: ApiCommand) -> Result<(), String> {
        match command {
            ApiCommand::Reset => {
                let machine = self
                    .controller
                    .running_mut()
                    .expect("reset requires a running machine");
                machine.cpu.reset(&mut machine.memory);
            }
            ApiCommand::InsertFloppy {
                drive_idx,
                path,
                data,
            } => {
                self.swap(drive_idx, Some((path, data)))?;
            }
            ApiCommand::EjectFloppy { drive_idx } => self.swap(drive_idx, None)?,
            ApiCommand::UpdateAudioSeparation { separation } => {
                if let Some(machine) = self.controller.running_mut() {
                    machine.audio.apply_separation(separation);
                }
                self.shared.lock().unwrap().stereo_separation = separation;
            }
            ApiCommand::Configure(config) => self.configure(*config)?,
            _ => unreachable!("lifecycle commands are handled before device commands"),
        }
        Ok(())
    }

    fn swap(&mut self, index: usize, replacement: Option<(String, Vec<u8>)>) -> Result<(), String> {
        let old = self.shared.lock().unwrap().floppy[index].clone();
        let path = if let Some(machine) = self.controller.running_mut() {
            if let (Some(MountedDisk::File(previous)), Some((path, _))) = (&old, &replacement)
                && machine.floppy_dirty(index)
                && (previous == path
                    || super::existing_paths_match(Path::new(previous), Path::new(path)))
            {
                // The bytes read by the API predate the dirty in-memory image.
                return Ok(());
            }
            flush_drive(&machine.floppy.drives[index], old.as_ref())?;
            if let Some((path, data)) = replacement {
                machine.insert_floppy(index, data);
                Some(path)
            } else {
                let _ = machine.eject_floppy(index);
                None
            }
        } else {
            replacement.map(|(path, _)| path)
        };
        self.shared.lock().unwrap().floppy[index] = path.map(MountedDisk::File);
        Ok(())
    }

    fn configure(&mut self, config: rumiga_api::MachineConfig) -> Result<(), String> {
        let mut state = self.shared.lock().unwrap();
        if let Some(machine) = self.controller.running_mut() {
            if state.network != config.network {
                self.network.configure(&config.network, machine)?;
                state.network_status = network_status_from_emulator(&config.network, machine);
            }
            if state.floppy_speed_percent != config.floppy_speed_percent {
                machine.set_floppy_speed_percent(config.floppy_speed_percent);
            }
            machine
                .audio
                .apply_separation(config.audio.stereo_separation);
        } else {
            state.network_status = rumiga_api::NetworkStatus::from_config(&config.network);
        }
        state.network = config.network;
        state.floppy_speed_percent = config.floppy_speed_percent;
        state.stereo_separation = config.audio.stereo_separation;
        state.display = config.display;
        drop(state);
        Ok(())
    }

    /// Stage the entire cold boot before publishing the running session.
    fn start(&mut self) -> Result<(), String> {
        let (paths, speed, separation, network) = {
            let s = self.shared.lock().unwrap();
            (
                s.floppy.clone(),
                s.floppy_speed_percent,
                s.stereo_separation,
                s.network.clone(),
            )
        };
        let mut next = MachineController::new();
        let machine = next.start(self.config.clone()).expect("empty controller");
        machine.load_rom(self.rom);
        machine.set_floppy_speed_percent(speed);
        machine.audio.apply_separation(separation);
        for (drive, path) in paths.iter().enumerate() {
            if let Some(MountedDisk::File(path)) = path {
                machine.mount_boot_floppy(
                    drive,
                    fs::read(path).map_err(|e| format!("DF{drive}: {e}"))?,
                );
            }
        }
        if let Some(path) = &self.launch.hdf_path {
            machine.insert_hdf(fs::read(path).map_err(|e| format!("HDF: {e}"))?);
        }
        let outputs = next_outputs(self.launch);
        attach_diagnostics(machine, &outputs)?;
        self.network.configure(&network, machine)?;
        let network_status = network_status_from_emulator(&network, machine);
        self.outputs = outputs;
        self.controller = next;
        let mut state = self.shared.lock().unwrap();
        state.network_status = network_status;
        state.lifecycle = self.controller.status();
        drop(state);
        Ok(())
    }

    /// Retain the complete session until all requested host writes succeed.
    fn finish_current(&mut self) -> Result<(), String> {
        let running = self.controller.status() == MachineStatus::Running;
        let frozen = self.controller.suspend().ok_or("Already stopped")?.state();
        let paths = self.shared.lock().unwrap().floppy.clone();
        if let Err(error) = finalize(frozen, &self.outputs, &paths) {
            if running {
                self.controller.resume();
            }
            return Err(error);
        }
        report_keyboard(&frozen.key_events);
        drop(self.controller.stop());
        self.deferred.clear();
        self.network.disconnect();
        self.restored_frame = None;
        Ok(())
    }

    pub fn stop(&mut self) -> Result<(), String> {
        self.finish_current()?;
        let mut state = self.shared.lock().unwrap();
        if let Some(mounts) = self.cold_floppies.take() {
            state.floppy = mounts;
            state.hdf_path.clone_from(&self.launch.hdf_path);
            state.hdf_write_policy = self.launch.hdf_write_policy;
        }
        state.lifecycle = self.controller.status();
        state.network_status = rumiga_api::NetworkStatus::from_config(&state.network);
        state.fps = 0.0;
        state.screenshot.clear();
        state.native_screenshot.clear();
        drop(state);
        Ok(())
    }
}

/// The first boot, later cold boots and headless captures share one setup.
pub fn attach_diagnostics(machine: &mut Emulator, args: &LaunchArgs) -> Result<(), String> {
    if args.record_input.is_some() && args.replay_input.is_some() {
        return Err("Options --record-input and --replay-input are mutually exclusive".into());
    }
    if let Some(path) = &args.replay_input {
        let text = fs::read_to_string(path)
            .map_err(|error| format!("Failed to read input recording '{path}': {error}"))?;
        let recording = InputRecording::parse(&text)
            .map_err(|error| format!("Invalid input recording '{path}': {error}"))?;
        eprintln!(
            "  Input:          replaying {} events over {} frames (digest {:#018x})",
            recording.len(),
            recording.last_frame().map_or(0, |frame| frame + 1),
            recording.digest()
        );
        machine.attach_input_replay(recording);
    }
    if args.record_input.is_some() {
        machine.start_input_recording();
        eprintln!("  Input:          recording");
    }
    if let Some(path) = &args.trace_cpu {
        let sink = FileTraceSink::create(path)
            .map_err(|error| format!("Failed to enable CPU tracing to '{path}': {error}"))?;
        machine.set_trace_sink(Box::new(sink), args.trace_limit);
    }
    Ok(())
}

fn finalize(
    state: &rumiga_core::MachineState,
    args: &LaunchArgs,
    paths: &[Option<MountedDisk>; 4],
) -> Result<(), String> {
    if let (Some(path), Some(recorder)) = (&args.record_input, &state.input_recorder) {
        let recording =
            InputRecording::from_events(recorder.events.clone()).map_err(|e| e.to_string())?;
        save_recording(path, &recording, state.frames_run)?;
    }
    write_hdf_snapshot_if_requested(&state.memory.ide, args)?;
    flush_dirty_media(state, args, paths)
}

/// Each cold boot starts at frame zero. Keep earlier per-session artifacts.
fn next_outputs(launch: &LaunchArgs) -> LaunchArgs {
    let mut args = launch.clone();
    for path in [
        &mut args.trace_cpu,
        &mut args.record_input,
        &mut args.hdf_snapshot_path,
    ]
    .into_iter()
    .flatten()
    {
        let mut index = 2;
        while Path::new(&format!("{path}.{index}")).exists() {
            index += 1;
        }
        *path = format!("{path}.{index}");
    }
    args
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

mod images;

#[cfg(test)]
mod tests;
