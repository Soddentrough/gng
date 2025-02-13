/* src/disks/util.rs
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

use std::fmt::Write;

use arrayvec::ArrayString;
use glob::glob;
use magpie_platform::disks::{DiskKind, DiskSmartInterfaceKind};
use tokio::runtime::Handle;
use udisks2::ata::AtaProxy;
use udisks2::drive::RotationRate;
use udisks2::nvme::controller::ControllerProxy;
use udisks2::Object;

use crate::disks::drive::{Block, Drive};
use crate::{read_i64, read_u64, sync};

const MK_TO_0_C: i64 = 273150;

pub fn kind<'a>(rt: &Handle, drive: &Drive<'a>) -> Option<DiskKind> {
    fn get_mmc_kind(device_id: &str) -> Option<DiskKind> {
        let Some(hwmon_idx) = device_id[6..].parse::<u64>().ok() else {
            return None;
        };

        let globs = match glob(&format!(
            "/sys/class/mmc_host/mmc{}/mmc{}*/type",
            hwmon_idx, hwmon_idx
        )) {
            Ok(globs) => globs,
            Err(err) => {
                log::warn!("Failed to read mmc type entry: {err:?}");
                return None;
            }
        };

        let mut res = None;
        for entry in globs {
            let Ok(path) = entry else {
                continue;
            };

            let Ok(kind) = std::fs::read_to_string(&path) else {
                log::error!("Could not read mmc type: {}", path.display());
                continue;
            };

            match kind.trim() {
                "SD" => {
                    res = Some(DiskKind::Sd);
                    break;
                }
                "MMC" => {
                    res = Some(DiskKind::EMmc);
                    break;
                }
                _ => {
                    log::error!("Unknown mmc type: '{kind}'");
                    continue;
                }
            }
        }

        res
    }

    let device_id = drive.block_device();

    if device_id.starts_with("nvme") {
        Some(DiskKind::NvMe)
    } else if device_id.starts_with("mmc") {
        get_mmc_kind(device_id)
    } else if device_id.starts_with("fd") {
        Some(DiskKind::Floppy)
    } else if device_id.starts_with("sr") {
        // TODO: specify what type better
        Some(DiskKind::Optical)
    } else {
        match sync!(rt, drive.proxy().rotation_rate()) {
            Ok(RotationRate::NonRotating) | Ok(RotationRate::Rotating(0)) => {
                if sync!(rt, drive.proxy().removable()).unwrap_or(false) {
                    // FIXME This was `Flash`, do we want that or something else?
                    Some(DiskKind::Ssd)
                } else {
                    Some(DiskKind::Ssd)
                }
            }
            Ok(RotationRate::Rotating(_)) => Some(DiskKind::Hdd),
            _ => None,
        }
    }
}

pub fn smart_interface<'a>(
    ata: Option<&AtaProxy<'a>>,
    nvme: Option<&ControllerProxy<'a>>,
) -> Option<DiskSmartInterfaceKind> {
    if ata.is_some() {
        Some(DiskSmartInterfaceKind::Ata)
    } else if nvme.is_some() {
        Some(DiskSmartInterfaceKind::NvMe)
    } else {
        None
    }
}

pub fn capacity<'a>(rt: &Handle, device_id: &str, blocks: &[Block<'a>]) -> Option<u64> {
    for block in blocks {
        let Ok(dev_path) = sync!(rt, block.proxy().device()) else {
            continue;
        };

        let dev_path_len = dev_path.len();
        let device_id_len = device_id.len();

        if dev_path_len <= device_id_len {
            continue;
        }

        let dev_path = &dev_path[dev_path_len - device_id_len - 1..dev_path.len() - 1];
        if dev_path == device_id.as_bytes() {
            return sync!(rt, block.proxy().size()).ok();
        }
    }

    let mut size_file = ArrayString::<256>::new();
    if let Err(e) = write!(&mut size_file, "/sys/block/{device_id}/size") {
        log::warn!("Failed to format disk size file: {e:?}");
        return None;
    }

    read_u64(size_file.as_str(), "disk size")
}

pub fn formatted<'a>(rt: &Handle, blocks: &[Block<'a>]) -> Option<u64> {
    let mut formatted = 0;

    for block in blocks {
        let part_size = block
            .partition()
            .map(|it| sync!(rt, it.size()).unwrap_or(0))
            .unwrap_or(0);
        let fs_size = block
            .filesystem()
            .map(|it| sync!(rt, it.size()).unwrap_or(0))
            .unwrap_or(0);
        let block_size = sync!(rt, block.proxy().size()).unwrap_or(0);

        formatted += part_size.max(fs_size).max(block_size);
    }

    Some(formatted)
}

pub fn is_system<'a>(device_id: &str, rt: &Handle, blocks: &[Block<'a>]) -> bool {
    for block in blocks {
        if let Some(fs) = block.filesystem() {
            let mount_points = match sync!(rt, fs.mount_points()) {
                Ok(mount_points) => mount_points,
                Err(e) => {
                    log::warn!("Failed to get mount points for `{device_id}`: {e}");
                    continue;
                }
            };

            for mut mount_point in mount_points {
                while mount_point[mount_point.len() - 1] == 0 {
                    mount_point.pop();
                }

                if mount_point == b"/" {
                    return true;
                }
            }
        }
    }

    false
}

pub fn temperature<'a>(device_id: &str, rt: &Handle, ata: Option<&AtaProxy<'a>>) -> Option<u32> {
    let mut hwmon_dirs = ArrayString::<256>::new();
    match write!(
        &mut hwmon_dirs,
        "/sys/block/{device_id}/device/hwmon[0-9]*/temp[0-9]*_input"
    ) {
        Err(e) => {
            log::warn!("Failed to format hwmon dirs: {e:?}");
            return None;
        }
        _ => {}
    }

    let glob = match glob(hwmon_dirs.as_str()) {
        Ok(glob) => glob,
        Err(e) => {
            log::warn!("Failed to glob hwmon dirs: {e:?}");
            return None;
        }
    };

    if let Some(temperature) = glob
        .filter_map(Result::ok)
        .filter_map(|f| read_i64(f.as_os_str().to_string_lossy().as_ref(), "temperature"))
        .map(|i| (i + MK_TO_0_C) as u32)
        .next()
    {
        return Some(temperature);
    }

    if let Some(ata) = ata {
        match sync!(rt, ata.smart_temperature()).map(|f| (f * 1000.) as u32) {
            Ok(temperature) => return Some(temperature),
            Err(e) => {
                log::warn!("Failed to get temperature from SMART data: {e}");
            }
        }
    }

    None
}

pub fn drive(rt: &Handle, udisks2: &udisks2::Client, disk_id: &str) -> Option<Object> {
    let object = match udisks2.object(format!("/org/freedesktop/UDisks2/block_devices/{disk_id}",))
    {
        Ok(object) => object,
        Err(e) => {
            log::error!("Failed to find block object {disk_id}: {e}",);
            return None;
        }
    };

    let block = match sync!(rt, object.block()) {
        Ok(block) => block,
        Err(e) => {
            log::error!("Failed to find block {disk_id}: {e}",);
            return None;
        }
    };

    let drive_path = match sync!(rt, block.drive()) {
        Ok(drive) => drive,
        Err(e) => {
            log::error!("Failed to find drive for {disk_id}: {e}",);
            return None;
        }
    };

    let drive_object = match udisks2.object(drive_path) {
        Ok(drive_object) => Some(drive_object),
        Err(e) => {
            log::error!("Failed to find drive object {disk_id}: {e}",);
            return None;
        }
    };

    drive_object
}
