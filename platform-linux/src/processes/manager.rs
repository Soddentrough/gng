use std::process::Command;

use libc::c_int;

use crate::util::ELEVATION_COMMAND;

pub struct ProcessManager;

macro_rules! send_signal {
    ($pids: expr, $signal: expr) => {
        if !Self::send_signals(&$pids, $signal) {
            log::warn!(
                "Failed to send signal {} to {:?}, trying elevated",
                $signal,
                $pids
            );
            Self::send_elevated_signals(&$pids, $signal);
        }
    };
}

impl magpie_platform::processes::ProcessManager for ProcessManager {
    fn new() -> Self
    where
        Self: Sized,
    {
        Self {}
    }

    fn terminate_processes(&self, pids: Vec<u32>) {
        send_signal!(pids, libc::SIGTERM);
    }

    fn kill_processes(&self, pids: Vec<u32>) {
        send_signal!(pids, libc::SIGKILL);
    }

    fn interrupt_processes(&self, pids: Vec<u32>) {
        send_signal!(pids, libc::SIGINT);
    }

    fn signal_user_one_processes(&self, pids: Vec<u32>) {
        send_signal!(pids, libc::SIGUSR1);
    }

    fn signal_user_two_processes(&self, pids: Vec<u32>) {
        send_signal!(pids, libc::SIGUSR2);
    }

    fn hangup_processes(&self, pids: Vec<u32>) {
        send_signal!(pids, libc::SIGHUP);
    }

    fn continue_processes(&self, pids: Vec<u32>) {
        send_signal!(pids, libc::SIGCONT);
    }

    fn suspend_processes(&self, pids: Vec<u32>) {
        send_signal!(pids, libc::SIGSTOP);
    }
}

impl ProcessManager {
    fn send_signals(pids: &Vec<u32>, signal: c_int) -> bool {
        let mut success = true;

        for pid in pids {
            let sig = unsafe { libc::kill(*pid as i32, signal) };

            success = success && sig == 0;
        }

        success
    }

    fn send_elevated_signals(pids: &Vec<u32>, signal: c_int) {
        let mut command = Command::new(ELEVATION_COMMAND[0]);
        let mut command = command
            .arg(ELEVATION_COMMAND[1])
            .arg("kill")
            .arg(format!("-{}", signal))
            .args(pids.iter().map(|pid| pid.to_string()));

        let status = command.status();

        if let Err(error) = status {
            log::error!("Failed to send elevated signal command: {:?}", error);
        }
    }
}
