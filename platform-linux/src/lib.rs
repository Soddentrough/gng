/* src/apps.rs
 *
 * Copyright 2025 Mission Center Developers
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * This program is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU General Public License for more details.
 *
 * You should have received a copy of the GNU General Public License
 * along with this program.  If not, see <http://www.gnu.org/licenses/>.
 *
 * SPDX-License-Identifier: GPL-3.0-or-later
 */

use std::sync::OnceLock;

mod memory;
mod processes;
mod apps;
mod gpus;

fn cpu_count() -> usize {
    static CPU_COUNT: OnceLock<usize> = OnceLock::new();

    CPU_COUNT
        .get_or_init(|| {
            let proc_stat = std::fs::read_to_string("/proc/stat").unwrap_or_else(|e| {
                log::error!("Failed to read /proc/stat: {}", e);
                "".to_owned()
            });

            proc_stat
                .lines()
                .map(|l| l.trim())
                .skip_while(|l| !l.starts_with("cpu"))
                .filter(|l| l.starts_with("cpu"))
                .count()
                .max(2)
                - 1
        })
        .clone()
}

fn is_snap() -> bool {
    static IS_SNAP: OnceLock<bool> = OnceLock::new();
    IS_SNAP
        .get_or_init(|| std::env::var_os("SNAP_CONTEXT").is_some())
        .clone()
}

fn sys_hz() -> usize {
    static HZ: OnceLock<usize> = OnceLock::new();

    HZ.get_or_init(
        || match nix::unistd::sysconf(nix::unistd::SysconfVar::CLK_TCK) {
            Ok(Some(hz)) => hz as usize,
            Ok(None) => {
                log::error!("Failed to get system hz: sysconf returned None");
                100
            }
            Err(e) => {
                log::error!("Failed to get system hz: {}", e);
                100
            }
        },
    )
        .clone()
}

fn sys_page_size() -> usize {
    static PAGE_SIZE: OnceLock<usize> = OnceLock::new();

    PAGE_SIZE
        .get_or_init(
            || match nix::unistd::sysconf(nix::unistd::SysconfVar::PAGE_SIZE) {
                Ok(Some(size)) => size as usize,
                Ok(None) => {
                    log::error!("Failed to get page size: sysconf returned None");
                    4096
                }
                Err(e) => {
                    log::error!("Failed to get page size: {}", e);
                    4096
                }
            },
        )
        .clone()
}

pub struct DataCacheTypes;
