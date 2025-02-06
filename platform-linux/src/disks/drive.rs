/* src/disks/drive.rs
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

use std::collections::HashMap;

use tokio::runtime::Handle;
use udisks2::block::BlockProxy;
use udisks2::drive::DriveProxy;
use udisks2::filesystem::FilesystemProxy;
use udisks2::partition::PartitionProxy;
use udisks2::Object;

use crate::sync;

#[derive(Debug)]
pub struct Block<'a> {
    proxy: BlockProxy<'a>,
    partition: Option<PartitionProxy<'a>>,
    filesystem: Option<FilesystemProxy<'a>>,
}

impl<'a> Block<'a> {
    pub fn new(
        proxy: BlockProxy<'a>,
        partition: Option<PartitionProxy<'a>>,
        filesystem: Option<FilesystemProxy<'a>>,
    ) -> Self {
        Self {
            proxy,
            partition,
            filesystem,
        }
    }

    pub fn proxy(&self) -> &BlockProxy<'a> {
        &self.proxy
    }

    pub fn partition(&self) -> Option<&PartitionProxy<'a>> {
        self.partition.as_ref()
    }

    pub fn filesystem(&self) -> Option<&FilesystemProxy<'a>> {
        self.filesystem.as_ref()
    }
}

#[derive(Debug)]
pub struct Drive<'a> {
    block_device: String,
    proxy: DriveProxy<'a>,
    object: Object,
    blocks: Vec<Block<'a>>,
}

impl<'a> Drive<'a> {
    pub fn new(proxy: DriveProxy<'a>, object: Object, blocks: Vec<Block<'a>>) -> Self {
        Self {
            block_device: String::new(),
            proxy,
            object,
            blocks,
        }
    }

    pub fn block_device(&self) -> &str {
        &self.block_device
    }

    pub fn proxy(&self) -> &DriveProxy<'a> {
        &self.proxy
    }

    pub fn object(&self) -> &Object {
        &self.object
    }

    pub fn blocks(&self) -> &[Block<'a>] {
        &self.blocks
    }
}

pub struct DriveMap<'a> {
    block_map: Vec<Drive<'a>>,
}

impl<'a> IntoIterator for DriveMap<'a> {
    type Item = Drive<'a>;
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        self.block_map.into_iter()
    }
}

pub fn drive_map<'a>(udisks2: &udisks2::Client, rt: &Handle) -> Option<DriveMap<'a>> {
    let mut objects = match sync!(rt, udisks2.object_manager().get_managed_objects()) {
        Ok(objects) => objects,
        Err(e) => {
            log::warn!("Failed to get managed objects: {e}");
            return None;
        }
    };

    let mut block_list = Vec::new();
    let mut drive_block_map = HashMap::new();
    let mut block_dev_map = HashMap::new();

    let sys_block_entries = sys_block_entries();

    for mut object in objects
        .drain()
        .map(|(obj_path, _)| unsafe { udisks2.object(obj_path).unwrap_unchecked() })
    {
        if let Ok(drive) = sync!(rt, object.drive()) {
            drive_block_map.insert(
                object.object_path().clone(),
                Drive::new(drive, object.clone(), Vec::new()),
            );
            continue;
        }

        let drive = if let Ok(block) = sync!(rt, object.block()) {
            let Ok(drive_obj_path) = sync!(rt, block.drive()) else {
                continue;
            };

            let Ok(mut device_file) = sync!(rt, block.device()) else {
                continue;
            };

            while device_file[device_file.len() - 1] == 0 {
                device_file.pop();
            }

            // SAFETY: Paths in `/dev` are always valid UTF-8
            if let Some(device_file) = unsafe { String::from_utf8_unchecked(device_file) }
                .rsplit('/')
                .next()
            {
                for entry in &sys_block_entries {
                    if device_file.starts_with(entry) {
                        block_dev_map.insert(drive_obj_path.clone(), entry.clone());
                        break;
                    }
                }
            }

            if drive_obj_path.as_str() == "/" {
                continue;
            }

            drive_obj_path
        } else {
            continue;
        };

        let partition = sync!(rt, object.partition());

        if let Ok(new_object) = sync!(rt, object.encrypted())
            .and_then(|e| sync!(rt, e.cleartext_device()))
            .map(|obj_path| unsafe { udisks2.object(obj_path).unwrap_unchecked() })
        {
            object = new_object
        }

        if let Ok(block) = sync!(rt, object.block()) {
            let fs = sync!(rt, object.filesystem());

            block_list.push((Block::new(block, partition.ok(), fs.ok()), drive));
        }
    }

    for (block, parent) in block_list {
        if let Some(drive) = drive_block_map.get_mut(&parent) {
            drive.blocks.push(block);
        }
    }

    let mut result = Vec::with_capacity(drive_block_map.len());
    for (path, mut drive) in &mut drive_block_map.drain() {
        if let Some(block_device) = block_dev_map.remove(&path) {
            drive.block_device = block_device;
            result.push(drive);
        } else {
            log::warn!("Drive without device file: `{path}`");
        }
    }

    Some(DriveMap { block_map: result })
}

fn sys_block_entries() -> Vec<String> {
    let mut entries = Vec::new();

    let dir = match std::fs::read_dir("/sys/block") {
        Ok(dir) => dir,
        Err(e) => {
            log::warn!("Failed to read `/sys/block`: {e}");
            return entries;
        }
    };

    for entry in dir.filter_map(Result::ok) {
        let entry = match entry.file_name().into_string() {
            Ok(entry) => entry,
            Err(e) => {
                log::warn!("Failed to convert `/sys/block` entry to string: {:?}", e);
                continue;
            }
        };

        entries.push(entry);
    }

    entries
}
