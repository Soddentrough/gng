/* src/disks/mod.rs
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

use trim_in_place::TrimInPlace;

use magpie_platform::disks::Disk;

use crate::{async_runtime, sync, system_bus};

use drive::drive_map;
pub use manager::DisksManager;
use stats::Stats;

mod drive;
mod manager;
mod smart_data;
mod stats;
mod util;

pub struct DisksCache {
    disks: Vec<Disk>,
    stats: Vec<Stats>,

    udisks2: Option<udisks2::Client>,
}

impl magpie_platform::disks::DisksCache for DisksCache {
    fn new() -> Self
    where
        Self: Sized,
    {
        let bus = match system_bus() {
            Some(bus) => bus.clone(),
            None => {
                return Self {
                    disks: Vec::new(),
                    stats: Vec::new(),
                    udisks2: None,
                }
            }
        };

        let rt = async_runtime();
        let udisks2 = match sync!(rt, udisks2::Client::new_for_connection(bus)) {
            Ok(udisks2) => Some(udisks2),
            Err(e) => {
                log::warn!("Failed to connect to udisks2: {}", e);
                None
            }
        };

        Self {
            disks: Vec::new(),
            stats: Vec::new(),
            udisks2,
        }
    }

    fn refresh(&mut self) {
        let Some(udisks2) = &self.udisks2 else {
            return;
        };

        let rt = async_runtime();
        let Some(drive_map) = drive_map(udisks2, rt) else {
            return;
        };

        let mut prev_disks = std::mem::take(&mut self.disks);
        let mut prev_stats = std::mem::take(&mut self.stats);

        for drive in drive_map.into_iter() {
            let mut prev_disk_index = None;
            for (i, disk) in prev_disks.iter().enumerate() {
                if disk.id == drive.block_device() {
                    prev_disk_index = Some(i);
                    break;
                }
            }

            let (mut disk, stats) = match prev_disk_index {
                Some(i) => (prev_disks.swap_remove(i), prev_stats.swap_remove(i)),
                None => (Disk::default(), Stats::default()),
            };

            let drive_ata = match sync!(rt, drive.object().drive_ata()) {
                Ok(ata) => Some(ata),
                Err(e) => {
                    log::warn!("Failed to get drive ATA: {}", e);
                    None
                }
            };

            let mut vendor = sync!(rt, drive.proxy().vendor())
                .map(|mut v| {
                    v.trim_in_place();
                    v
                })
                .ok()
                .and_then(|v| if v.is_empty() { None } else { Some(v) });
            let model = sync!(rt, drive.proxy().model())
                .map(|mut v| {
                    v.trim_in_place();
                    v
                })
                .ok()
                .and_then(|v| if v.is_empty() { None } else { Some(v) })
                .and_then(|v| {
                    let mut has_vendor = false;
                    if let Some(vendor) = &vendor {
                        has_vendor = v.starts_with(vendor);
                    }
                    if has_vendor {
                        vendor = None;
                    }

                    Some(v)
                });
            let model = match (vendor, model) {
                (Some(vendor), Some(model)) => Some(format!("{} {}", vendor, model)),
                (Some(vendor), None) => Some(vendor),
                (None, Some(model)) => Some(model),
                (None, None) => None,
            };

            disk.id = drive.block_device().to_owned();
            disk.model = model;
            disk.kind = util::kind(rt, &drive).map(|kind| kind.into());
            disk.smart_interface = util::smart_interface(
                drive_ata.as_ref(),
                sync!(rt, drive.object().nvme_controller()).ok().as_ref(),
            )
            .map(|kind| kind.into());
            disk.capacity_bytes =
                util::capacity(rt, drive.block_device(), drive.blocks()).unwrap_or(0);
            disk.formatted_bytes = util::formatted(rt, drive.blocks());
            disk.is_system = util::is_system(drive.block_device(), rt, drive.blocks());

            let mut new_stats = Stats::load(drive.block_device());
            new_stats.update(&stats, &mut disk);

            disk.ejectable = sync!(rt, drive.proxy().ejectable()).unwrap_or(false);
            disk.temperature_milli_k =
                util::temperature(drive.block_device(), rt, drive_ata.as_ref());

            self.disks.push(disk);
            self.stats.push(new_stats);
        }
    }

    fn cached_entries(&self) -> &[Disk] {
        &self.disks
    }
}

#[cfg(test)]
mod tests {
    use magpie_platform::disks::DisksCache;

    #[test]
    fn test_disks_cache() {
        let mut cache = super::DisksCache::new();
        cache.refresh();
    }
}
