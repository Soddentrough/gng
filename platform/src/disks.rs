/* src/disks.rs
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

use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;
use rayon::ThreadPool;

pub type DiskKind = types::disks::DiskKind;
pub type DiskSmartInterfaceKind = types::disks::smart_interface::Kind;
pub type Disk = types::disks::Disk;

pub type DiskList = types::disks::disks_response::DiskList;
pub type DisksResponseKind = types::disks::disks_response::Response;
pub type DisksRequest = types::disks::DisksRequest;
pub type DisksResponse = types::disks::DisksResponse;
pub type DisksResponseError = types::disks::DisksResponseError;

pub trait DisksCache {
    fn new() -> Self
    where
        Self: Sized;

    fn refresh(&mut self);
    fn cached_entries(&self) -> &[Disk];
}

pub struct DisksHandler<DC>
where
    DC: DisksCache,
{
    pub(crate) disks: Mutex<DC>,
    pub(crate) local_cache: Mutex<Vec<Disk>>,
    refreshing: AtomicBool,
}

impl<DC> DisksHandler<DC>
where
    DC: DisksCache + Send,
{
    pub fn new() -> Self {
        Self {
            disks: Mutex::new(DC::new()),
            local_cache: Mutex::new(Vec::new()),
            refreshing: AtomicBool::new(false),
        }
    }

    pub fn refresh(&self) {
        let mut disks = self.disks.lock();
        disks.refresh();
        *self.local_cache.lock() = disks.cached_entries().to_vec();
    }

    pub fn refresh_async(&'static self, thread_pool: &ThreadPool) {
        if self.refreshing.fetch_or(true, Ordering::AcqRel) {
            return;
        }

        thread_pool.spawn(move || {
            let start = std::time::Instant::now();

            self.refresh();
            self.refreshing.store(false, Ordering::Release);

            log::debug!("PERF: Refreshed disk information in {:?}", start.elapsed());
        });
    }
}
