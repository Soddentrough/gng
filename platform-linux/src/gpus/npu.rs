/* src/gpus/npu.rs
 *
 * Copyright 2026 Mission Center Developers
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

use std::fs::File;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::collections::HashMap;

const DRM_IOCTL_BASE: u8 = b'd';
const DRM_IOCTL_VERSION: u8 = 0;
const DRM_COMMAND_BASE: u8 = 0x40;
const DRM_AMDXDNA_GET_INFO: u8 = 7;
const DRM_AMDXDNA_QUERY_CLOCK_METADATA: u32 = 3;
const DRM_AMDXDNA_QUERY_SENSORS: u32 = 4;
const DRM_AMDXDNA_QUERY_RESOURCE_INFO: u32 = 12;

const AMDXDNA_SENSOR_TYPE_POWER: u8 = 0;
const AMDXDNA_SENSOR_TYPE_COLUMN_UTILIZATION: u8 = 1;

const IOC_WRITE: u32 = 1;
const IOC_READ: u32 = 2;

const fn ioc(dir: u32, ty: u8, nr: u8, size: usize) -> libc::c_ulong {
    ((dir << 30) | ((ty as u32) << 8) | (nr as u32) | ((size as u32) << 16)) as libc::c_ulong
}

const fn iowr<T>(ty: u8, nr: u8) -> libc::c_ulong {
    ioc(IOC_READ | IOC_WRITE, ty, nr, std::mem::size_of::<T>())
}

#[repr(C)]
struct AmdxdnaDrmGetInfo {
    param: u32,
    buffer_size: u32,
    buffer: u64,
}

#[repr(C)]
struct DrmVersion {
    version_major: libc::c_int,
    version_minor: libc::c_int,
    version_patchlevel: libc::c_int,
    name_len: libc::size_t,
    name: *mut libc::c_char,
    date_len: libc::size_t,
    date: *mut libc::c_char,
    desc_len: libc::size_t,
    desc: *mut libc::c_char,
}

#[repr(C)]
#[derive(Default)]
pub struct AmdxdnaDrmGetResourceInfo {
    pub npu_clk_max: u64,
    pub npu_tops_max: u64,
    pub npu_task_max: u64,
    pub npu_tops_curr: u64,
    pub npu_task_curr: u64,
}

#[repr(C)]
#[derive(Default)]
struct AmdxdnaDrmQueryClock {
    name: [u8; 16],
    freq_mhz: u32,
    _pad: u32,
}

#[repr(C)]
#[derive(Default)]
struct AmdxdnaDrmQueryClockMetadata {
    mp_npu_clock: AmdxdnaDrmQueryClock,
    h_clock: AmdxdnaDrmQueryClock,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct AmdxdnaDrmQuerySensor {
    pub label: [u8; 64],
    pub input: u32,
    pub max: u32,
    pub average: u32,
    pub highest: u32,
    pub status: [u8; 64],
    pub units: [u8; 16],
    pub unitm: i8,
    pub sensor_type: u8,
    pub _pad: [u8; 6],
}

impl Default for AmdxdnaDrmQuerySensor {
    fn default() -> Self {
        unsafe { std::mem::zeroed() }
    }
}

pub struct AmdNpu {
    pub accel_name: String,
    pub pci_slot: String,
    pub device_name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub _sysfs_path: PathBuf,
    pub hwmon_path: Option<PathBuf>,
}

impl AmdNpu {
    pub fn from_sysfs_path(path: &Path) -> Option<Self> {
        let device_path = path.join("device");
        let uevent_contents = read_uevent(device_path.join("uevent"));

        let driver = uevent_contents.get("DRIVER")?;
        if driver != "amdxdna" {
            return None;
        }

        let pci_slot = uevent_contents.get("PCI_SLOT_NAME")?.to_string();

        let pci_id = uevent_contents.get("PCI_ID")?;
        let (vid_str, pid_str) = pci_id.split_once(':').unwrap_or(("0", "0"));
        let vendor_id = u32::from_str_radix(vid_str, 16).unwrap_or(0x1002);
        let device_id = u32::from_str_radix(pid_str, 16).unwrap_or(0);

        let mut hwmon_path = None;
        if let Ok(hwmon_entries) = glob::glob(&format!("{}/hwmon/hwmon?", device_path.to_string_lossy())) {
            if let Some(Ok(hwmon_entry)) = hwmon_entries.into_iter().next() {
                hwmon_path = Some(hwmon_entry);
            }
        }

        let accel_name = path.file_name()?.to_string_lossy().to_string();
        let device_name = "AMD Ryzen AI NPU".to_string();

        Some(Self {
            accel_name,
            pci_slot,
            device_name,
            vendor_id,
            device_id,
            _sysfs_path: path.to_path_buf(),
            hwmon_path,
        })
    }

    pub fn query_clock_metadata(&self) -> Option<(u64, u64)> {
        let dev_path = format!("/dev/accel/{}", self.accel_name);
        let file = File::open(&dev_path).ok()?;
        let fd = file.as_raw_fd();

        let mut clock_metadata = AmdxdnaDrmQueryClockMetadata::default();
        let mut get_info = AmdxdnaDrmGetInfo {
            param: DRM_AMDXDNA_QUERY_CLOCK_METADATA,
            buffer_size: std::mem::size_of::<AmdxdnaDrmQueryClockMetadata>() as u32,
            buffer: &mut clock_metadata as *mut _ as u64,
        };

        let ioctl_cmd =
            iowr::<AmdxdnaDrmGetInfo>(DRM_IOCTL_BASE, DRM_COMMAND_BASE + DRM_AMDXDNA_GET_INFO);

        let ret = unsafe { libc::ioctl(fd, ioctl_cmd, &mut get_info) };
        if ret < 0 {
            return None;
        }

        let h_clock_hz = clock_metadata.h_clock.freq_mhz as u64 * 1_000_000;
        let mp_npu_clock_hz = clock_metadata.mp_npu_clock.freq_mhz as u64 * 1_000_000;

        Some((h_clock_hz, mp_npu_clock_hz))
    }

    pub fn drm_version(&self) -> Option<(i32, i32)> {
        let dev_path = format!("/dev/accel/{}", self.accel_name);
        let file = File::open(&dev_path).ok()?;
        let fd = file.as_raw_fd();

        let mut version = DrmVersion {
            version_major: 0,
            version_minor: 0,
            version_patchlevel: 0,
            name_len: 0,
            name: std::ptr::null_mut(),
            date_len: 0,
            date: std::ptr::null_mut(),
            desc_len: 0,
            desc: std::ptr::null_mut(),
        };

        let ioctl_cmd = iowr::<DrmVersion>(DRM_IOCTL_BASE, DRM_IOCTL_VERSION);

        let ret = unsafe { libc::ioctl(fd, ioctl_cmd, &mut version) };
        if ret < 0 {
            return None;
        }

        Some((version.version_major, version.version_minor))
    }

    pub fn has_drm_version(&self, required_major: i32, required_minor: i32) -> bool {
        if let Some((major, minor)) = self.drm_version() {
            major > required_major || (major == required_major && minor >= required_minor)
        } else {
            false
        }
    }

    pub fn query_resource_info(&self) -> Option<AmdxdnaDrmGetResourceInfo> {
        let dev_path = format!("/dev/accel/{}", self.accel_name);
        let file = File::open(&dev_path).ok()?;
        let fd = file.as_raw_fd();

        let mut resource_info = AmdxdnaDrmGetResourceInfo::default();
        let mut get_info = AmdxdnaDrmGetInfo {
            param: DRM_AMDXDNA_QUERY_RESOURCE_INFO,
            buffer_size: std::mem::size_of::<AmdxdnaDrmGetResourceInfo>() as u32,
            buffer: &mut resource_info as *mut _ as u64,
        };

        let ioctl_cmd =
            iowr::<AmdxdnaDrmGetInfo>(DRM_IOCTL_BASE, DRM_COMMAND_BASE + DRM_AMDXDNA_GET_INFO);

        let ret = unsafe { libc::ioctl(fd, ioctl_cmd, &mut get_info) };
        if ret < 0 {
            return None;
        }

        Some(resource_info)
    }

    pub fn query_sensors(&self) -> Option<Vec<AmdxdnaDrmQuerySensor>> {
        let dev_path = format!("/dev/accel/{}", self.accel_name);
        let file = File::open(&dev_path).ok()?;
        let fd = file.as_raw_fd();

        let mut sensors = [AmdxdnaDrmQuerySensor::default(); 16];
        let mut get_info = AmdxdnaDrmGetInfo {
            param: DRM_AMDXDNA_QUERY_SENSORS,
            buffer_size: std::mem::size_of_val(&sensors) as u32,
            buffer: sensors.as_mut_ptr() as u64,
        };

        let ioctl_cmd =
            iowr::<AmdxdnaDrmGetInfo>(DRM_IOCTL_BASE, DRM_COMMAND_BASE + DRM_AMDXDNA_GET_INFO);

        let ret = unsafe { libc::ioctl(fd, ioctl_cmd, &mut get_info) };
        if ret < 0 {
            return None;
        }

        let actual_sensors =
            get_info.buffer_size as usize / std::mem::size_of::<AmdxdnaDrmQuerySensor>();
        Some(sensors[..actual_sensors].to_vec())
    }

    pub fn usage_percent(&self) -> Option<f32> {
        if !self.has_drm_version(0, 7) {
            return None;
        }

        let sensors = self.query_sensors()?;
        let mut usage_sum = 0.0;
        let mut usage_count = 0;
        for s in &sensors {
            if s.sensor_type == AMDXDNA_SENSOR_TYPE_COLUMN_UTILIZATION {
                let val = s.input as f64 * 10.0f64.powi(s.unitm as i32);
                usage_sum += val;
                usage_count += 1;
            }
        }
        if usage_count > 0 {
            return Some((usage_sum / (usage_count as f64)) as f32);
        }
        None
    }

    pub fn power_draw_watts(&self) -> Option<f32> {
        if let Some(sensors) = self.query_sensors() {
            for s in &sensors {
                if s.sensor_type == AMDXDNA_SENSOR_TYPE_POWER {
                    let val = s.input as f64 * 10.0f64.powi(s.unitm as i32);
                    return Some(val as f32);
                }
            }
        }
        // Fallback to hwmon
        let hwmon = self.hwmon_path.as_ref()?;
        read_parsed::<isize>(&hwmon.join("power1_average"))
            .map(|power| power as f32 / 1_000_000.0)
    }

    pub fn max_power_draw_watts(&self) -> Option<f32> {
        let hwmon = self.hwmon_path.as_ref()?;
        read_parsed::<isize>(&hwmon.join("power1_cap_max"))
            .map(|power| power as f32 / 1_000_000.0)
            .or_else(|| {
                read_parsed::<isize>(&hwmon.join("power1_cap"))
                    .map(|power| power as f32 / 1_000_000.0)
            })
    }

    pub fn temperature_c(&self) -> Option<f32> {
        let hwmon = self.hwmon_path.as_ref()?;
        read_parsed::<isize>(&hwmon.join("temp1_input"))
            .map(|temp| temp as f32 / 1000.0)
    }
}

fn read_uevent<P: AsRef<Path>>(path: P) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Ok(content) = std::fs::read_to_string(path) {
        for line in content.lines() {
            if let Some((key, val)) = line.split_once('=') {
                map.insert(key.to_string(), val.to_string());
            }
        }
    }
    map
}

fn read_parsed<T: std::str::FromStr>(path: &Path) -> Option<T> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|content| content.trim().parse::<T>().ok())
}
