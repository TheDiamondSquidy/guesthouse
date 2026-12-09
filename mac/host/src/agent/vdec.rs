// SPDX-License-Identifier: GPL-2.0-or-later
//! Manages the per-VM `guesthouse-vdec` VideoToolbox decode helper for Windows guests.

use super::{Agent, lock};
use crate::launch::{self, Launch};
use crate::process::{self, Pid};
use crate::tools::{self, Places, Tool};
use std::fs::{self, File};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;

pub(super) const VDEC_PID_FILE: &str = "vdec.pid";
pub(super) const VDEC_LOG_FILE: &str = "vdec.out";
pub(super) const VDEC_SOCKET_FILE: &str = "vdec.sock";

pub(super) fn should_spawn(kind: &str) -> bool {
    kind == launch::WINDOWS
}

fn resolve_vdec(configured: Option<&Path>, signed: bool) -> Option<PathBuf> {
    if let Some(path) = configured.filter(|path| path.is_file()) {
        return Some(path.to_path_buf());
    }
    tools::locate(Tool::Vdec, &Places::on_this_mac(Tool::Vdec, None, None, signed))
        .ok()
        .map(|found| found.path)
}

impl Agent {
    /// Starts `guesthouse-vdec` for Windows machines when the helper binary is available.
    pub(super) fn start_vdec(&self, id: &str, launch: &Launch) {
        if !should_spawn(&launch.kind) {
            return;
        }
        self.stop_vdec(id, &launch.run_dir);
        let Some(vdec) = resolve_vdec(self.shared.config.vdec.as_deref(), self.shared.config.signed) else {
            eprintln!("guesthouse-agent: {id}: guesthouse-vdec not found; skipping video decode helper");
            return;
        };

        let run_dir = &launch.run_dir;
        let log_path = run_dir.join(VDEC_LOG_FILE);
        let pid_file = run_dir.join(VDEC_PID_FILE);
        let socket_path = run_dir.join(VDEC_SOCKET_FILE);
        let log = match File::create(&log_path) {
            Ok(file) => file,
            Err(error) => {
                eprintln!("guesthouse-agent: {id}: cannot write {}: {error}", log_path.display());
                return;
            }
        };
        let Ok(err_log) = log.try_clone() else {
            return;
        };

        let mut command = Command::new(&vdec);
        command
            .arg("--socket")
            .arg(&socket_path)
            .current_dir(run_dir)
            .stdin(Stdio::null())
            .stdout(log)
            .stderr(err_log)
            .process_group(0);

        match command.spawn() {
            Ok(mut child) => {
                let pid = process::identify(child.id() as i32)
                    .unwrap_or(Pid { pid: child.id() as i32, started: "0.000000".into() });
                let _ = process::write_file(&pid_file, &pid);
                if let Some(slot) = lock(&self.shared.slots).get_mut(id) {
                    slot.vdec = Some(pid);
                }
                thread::spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(error) => {
                eprintln!("guesthouse-agent: {id}: cannot start {}: {error}", vdec.display());
            }
        }
    }

    /// Stops any `guesthouse-vdec` helper tracked for `id` or recorded in `run_dir`.
    pub(super) fn stop_vdec(&self, id: &str, run_dir: &Path) {
        let slot_pid = lock(&self.shared.slots).get_mut(id).and_then(|slot| slot.vdec.take());
        let pid_file = run_dir.join(VDEC_PID_FILE);
        let file_pid = process::read_file(&pid_file);
        for pid in slot_pid.into_iter().chain(file_pid) {
            if process::is_running(&pid) {
                let _ = process::terminate(&pid);
            }
        }
        let _ = fs::remove_file(&pid_file);
        let _ = fs::remove_file(run_dir.join(VDEC_SOCKET_FILE));
    }

    /// Re-attaches to a `guesthouse-vdec` helper of a running machine after an agent restart.
    pub(super) fn adopt_vdec(&self, id: &str, run_dir: &Path) {
        let pid_file = run_dir.join(VDEC_PID_FILE);
        let Some(pid) = process::read_file(&pid_file) else {
            return;
        };
        if !process::is_running(&pid) {
            let _ = fs::remove_file(&pid_file);
            return;
        }
        if let Some(slot) = lock(&self.shared.slots).get_mut(id) {
            slot.vdec = Some(pid);
        }
    }

    /// Cleans up a `guesthouse-vdec` process left behind without its QEMU.
    pub(super) fn end_leftover_vdec(&self, id: &str, run_dir: &Path) {
        let pid_file = run_dir.join(VDEC_PID_FILE);
        if let Some(pid) = process::read_file(&pid_file)
            && process::is_running(&pid)
        {
            eprintln!("guesthouse-agent: {id}: ending a guesthouse-vdec left without its QEMU");
            let _ = process::terminate(&pid);
        }
        let _ = fs::remove_file(&pid_file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn vdec_spawns_only_for_windows_guests() {
        assert!(should_spawn(launch::WINDOWS));
        assert!(!should_spawn(launch::LINUX));
        assert!(!should_spawn(""));
    }

    #[test]
    fn resolve_vdec_uses_configured_file_when_present() {
        let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("gh-vdec-test-{unique}"));
        fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("guesthouse-vdec");
        fs::write(&bin, b"").unwrap();
        assert_eq!(resolve_vdec(Some(&bin), false), Some(bin.clone()));
        assert_eq!(resolve_vdec(Some(&bin), true), Some(bin));
        let _ = fs::remove_dir_all(&dir);
    }
}
