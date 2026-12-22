// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Fabian Schmieder

//! All fallible restore checks run before finalizing the outgoing session.

use super::{DesktopSession, MachineController, MachineStatus, MountedDisk, next_outputs};
use crate::{
    ApiJsonResponse, StatusCode, api_error_response, api_ok_response, network_status_from_emulator,
    prepare_capture_frame, slots::Slot,
};
use rumiga_api::HdfWritePolicy;
use rumiga_core::MachineState;

impl DesktopSession<'_> {
    pub(super) fn save(&mut self, slot: &Slot, overwrite: bool) -> ApiJsonResponse {
        let running = self.controller.status() == MachineStatus::Running;
        let Some(frozen) = self.controller.suspend() else {
            return api_error_response(
                StatusCode::CONFLICT,
                "machine_stopped",
                "Start a machine or load a saved state before saving.",
            );
        };
        let response = slot.save(frozen, overwrite);
        if running {
            self.controller.resume();
        }
        response
    }

    // The window, clock and cold boot profile belong to the desktop launch.
    fn compatible(&self, image: &MachineState) -> bool {
        let config = &image.memory.config;
        config.cpu_type == self.config.cpu_type
            && config.video_standard == self.config.video_standard
            && config.gayle_cia_decode == self.config.gayle_cia_decode
            && config.chip_ram_size == self.config.chip_ram_size
            && config.slow_ram_size == self.config.slow_ram_size
            && config.fast_ram_size == self.config.fast_ram_size
            && image.memory.rom == self.rom
    }

    pub(super) fn load(&mut self, slot: &Slot) -> ApiJsonResponse {
        let loaded = match slot.load() {
            Ok(machine) => machine,
            Err(response) => return response,
        };
        if !self.compatible(loaded.state()) {
            return api_error_response(
                StatusCode::CONFLICT,
                "incompatible_machine",
                "Start Rumiga with the same CPU, memory, video standard and ROM as the saved state.",
            );
        }
        let (display, network) = {
            let state = self.shared.lock().unwrap();
            (state.display.clone(), state.network.clone())
        };
        // Inspect the prepared devices without executing any instructions.
        let machine = loaded.resume();
        let status = network_status_from_emulator(&network, &machine);
        if network.enabled() != status.a2065_present
            || (network.enabled()
                && !network
                    .mac_address
                    .eq_ignore_ascii_case(&status.a2065_card_mac_address))
        {
            return api_error_response(
                StatusCode::CONFLICT,
                "incompatible_network",
                "Match the saved network backend and MAC address before loading.",
            );
        }
        let height = usize::from(machine.active_height());
        let Ok(frame) = prepare_capture_frame(
            machine.framebuffer(),
            &display,
            Some(&machine.playfield),
            machine.video_standard(),
        ) else {
            return api_error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "invalid_state_display",
                "Cannot display the saved framebuffer.",
            );
        };
        let loaded = machine.suspend();

        if self.controller.status() != MachineStatus::Stopped
            && let Err(error) = self.finish_current()
        {
            eprintln!("Cannot finalize the current session: {error}");
            return api_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "session_write_failed",
                "Could not save the current session's media. The session remains attached.",
            );
        }
        self.outputs = next_outputs(self.launch);
        self.outputs.hdf_path = None;
        self.outputs.hdf_snapshot_path = None;
        self.outputs.hdf_write_policy = HdfWritePolicy::ReadOnly;
        self.network.reconnect(&network);

        let image = loaded.state();
        let mut state = self.shared.lock().unwrap();
        self.cold_floppies
            .get_or_insert_with(|| state.floppy.clone());
        state.floppy = image
            .floppy
            .drives
            .each_ref()
            .map(|drive| drive.data.as_ref().map(|_| MountedDisk::Embedded));
        state.hdf_path = image
            .memory
            .ide
            .disk_data
            .as_ref()
            .map(|_| "Embedded hardfile".to_owned());
        state.hdf_write_policy = HdfWritePolicy::ReadOnly;
        state.floppy_speed_percent = image.floppy.speed_percent;
        let mix = image.audio.channel_mix[0];
        state.stereo_separation = mix.left_pct.saturating_sub(mix.right_pct);
        state.network_status = status;
        state.publish_frame(&frame, &image.framebuffer, height);
        state.fps = 0.0;
        self.restored_frame = Some(frame);
        self.controller = MachineController::from(loaded);
        state.lifecycle = self.controller.status();
        drop(state);
        api_ok_response(())
    }
}
