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
use trim_in_place::TrimInPlace;
use udisks2::ata::AtaProxy;
use udisks2::block::BlockProxy;
use udisks2::drive::{DriveProxy, MediaCompatibility, RotationRate};
use udisks2::filesystem::FilesystemProxy;
use udisks2::nvme::controller::ControllerProxy;
use udisks2::Object;

use crate::{read_i64, read_u64, sync};

const MK_TO_0_C: i64 = 273150;

pub fn model(disk_id: &str) -> Option<String> {
    let mut model_dir = ArrayString::<256>::new();

    match write!(&mut model_dir, "/sys/block/{disk_id}/device/vendor") {
        Err(e) => {
            log::warn!("Failed to format vendor device directory: {e:?}");
            return None;
        }
        _ => {}
    }
    let mut vendor = std::fs::read_to_string(model_dir.as_str())
        .ok()
        .and_then(|mut vendor| {
            vendor.trim_in_place();
            if vendor.is_empty() {
                None
            } else {
                Some(vendor)
            }
        });

    model_dir.clear();
    match write!(&mut model_dir, "/sys/block/{disk_id}/device/model") {
        Err(e) => {
            log::warn!("Failed to format model device directory: {e:?}");
            return None;
        }
        _ => {}
    }
    let model = std::fs::read_to_string(model_dir.as_str())
        .ok()
        .and_then(|mut model| {
            model.trim_in_place();
            if model.is_empty() {
                None
            } else {
                Some(model)
            }
        })
        .and_then(|model| {
            let mut has_vendor = false;
            if let Some(vendor) = &vendor {
                has_vendor = model.starts_with(vendor);
            }
            if has_vendor {
                vendor = None;
            }

            Some(model)
        });

    match (vendor, model) {
        (Some(vendor), Some(model)) => Some(format!("{} {}", vendor, model)),
        (Some(vendor), None) => Some(vendor),
        (None, Some(model)) => Some(model),
        (None, None) => None,
    }
}

pub fn kind<'a>(
    rt: &Handle,
    disk_id: &str,
    drive_proxy: Option<&DriveProxy<'a>>,
) -> Option<DiskKind> {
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

    if disk_id.starts_with("nvme") {
        Some(DiskKind::NvMe)
    } else if disk_id.starts_with("mmc") {
        get_mmc_kind(disk_id)
    } else if disk_id.starts_with("fd") {
        Some(DiskKind::Floppy)
    } else if disk_id.starts_with("sr") {
        Some(DiskKind::Optical)
    } else if let Some(proxy) = drive_proxy {
        if let Ok(media_compat) = sync!(rt, proxy.media()) {
            match media_compat {
                MediaCompatibility::Thumb => {
                    return Some(DiskKind::ThumbDrive);
                }
                MediaCompatibility::Flash
                | MediaCompatibility::FlashCf
                | MediaCompatibility::FlashMs
                | MediaCompatibility::FlashSd
                | MediaCompatibility::FlashSdhc
                | MediaCompatibility::FlashSdxc
                | MediaCompatibility::FlashMmc
                | MediaCompatibility::FlashSdio
                | MediaCompatibility::FlashSdCombo => {
                    return Some(DiskKind::Sd);
                }
                _ => {}
            }
        }

        let rotation_rate = sync!(rt, proxy.rotation_rate());
        match rotation_rate {
            Ok(RotationRate::NonRotating) | Ok(RotationRate::Rotating(0)) => Some(DiskKind::Ssd),
            Ok(RotationRate::Rotating(_) | RotationRate::Unknown) => {
                log::debug!("Detected rotating disk: {disk_id}. If this is wrong run: `cat /sys/block/{disk_id}/queue/rotational` to confirm.");
                Some(DiskKind::Hdd)
            }
            _ => None,
        }
    } else {
        None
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

pub fn capacity<'a>(
    rt: &Handle,
    device_id: &str,
    block_proxy: Option<&BlockProxy<'a>>,
) -> Option<u64> {
    if let Some(size) = block_proxy.and_then(|bp| sync!(rt, bp.size()).ok()) {
        return Some(size);
    }

    let mut size_file = ArrayString::<256>::new();
    if let Err(e) = write!(&mut size_file, "/sys/block/{device_id}/size") {
        log::warn!("Failed to format disk size file: {e:?}");
        return None;
    }

    read_u64(size_file.as_str(), "disk size").and_then(
        |cap| {
            if cap == 0 {
                None
            } else {
                Some(cap)
            }
        },
    )
}

pub fn formatted<'a>(
    rt: &Handle,
    partitions: &[Object],
    filesystems: &[Option<FilesystemProxy<'a>>],
) -> Option<u64> {
    debug_assert_eq!(partitions.len(), filesystems.len());

    let mut formatted = 0;

    for (index, partition) in partitions.iter().enumerate() {
        let part_size = sync!(rt, partition.partition())
            .ok()
            .and_then(|part| sync!(rt, part.size()).ok())
            .unwrap_or(0);
        let fs_size = filesystems[index]
            .as_ref()
            .and_then(|fs| sync!(rt, fs.size()).ok())
            .unwrap_or(0);
        let block_size = sync!(rt, partition.block())
            .ok()
            .and_then(|block| sync!(rt, block.size()).ok())
            .unwrap_or(0);

        formatted += part_size.max(fs_size).max(block_size);
    }

    Some(formatted)
}

pub fn is_system<'a>(
    device_id: &str,
    rt: &Handle,
    filesystems: &[Option<FilesystemProxy<'a>>],
) -> bool {
    for fs in filesystems.iter().filter_map(|fs| fs.as_ref()) {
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

pub fn object(udisks2: &udisks2::Client, disk_id: &str) -> Option<Object> {
    let mut block_dev_path = ArrayString::<256>::new();
    match write!(
        &mut block_dev_path,
        "/org/freedesktop/UDisks2/block_devices/{disk_id}"
    ) {
        Err(e) => {
            log::warn!("Failed to format block device DBus path dirs: {e:?}");
            return None;
        }
        _ => {}
    }

    match udisks2.object(block_dev_path.as_str()) {
        Ok(object) => Some(object),
        Err(e) => {
            log::warn!("Failed to find block object {disk_id}: {e}",);
            None
        }
    }
}

pub fn block(rt: &Handle, object: &Object, disk_id: &str) -> Option<BlockProxy<'static>> {
    let block = match sync!(rt, object.block()) {
        Ok(block) => block,
        Err(e) => {
            log::error!("Failed to find block {disk_id}: {e}",);
            return None;
        }
    };

    Some(block)
}

pub fn partitions(rt: &Handle, udisks2: &udisks2::Client, block_dev_obj: &Object) -> Vec<Object> {
    let partitions = sync!(rt, async {
        match block_dev_obj.partition_table().await {
            Ok(pt) => {
                if let Ok(mut partitions) = pt.partitions().await {
                    partitions
                        .drain(..)
                        .map(|obj| unsafe { udisks2.object(obj).unwrap_unchecked() })
                        .collect()
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        }
    });

    partitions
}

pub fn filesystems(
    rt: &Handle,
    udisks2: &udisks2::Client,
    partitions: &[Object],
) -> Vec<Option<FilesystemProxy<'static>>> {
    let mut result = Vec::new();
    for partition in partitions {
        let mut object = partition.clone();
        if let Ok(new_object) = sync!(rt, object.encrypted())
            .and_then(|e| sync!(rt, e.cleartext_device()))
            .map(|obj_path| unsafe { udisks2.object(obj_path).unwrap_unchecked() })
        {
            object = new_object
        }

        result.push(sync!(rt, object.filesystem()).ok());
    }

    result
}

pub fn drive(
    rt: &Handle,
    udisks2: &udisks2::Client,
    block: &BlockProxy,
    disk_id: &str,
) -> Option<Object> {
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
