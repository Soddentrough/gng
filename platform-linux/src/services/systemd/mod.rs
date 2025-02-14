/* src/services/systemd/mod.rs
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

use thiserror::Error;
use tokio::runtime::Handle;
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, Proxy};

use magpie_platform::services::Service;

use crate::{async_runtime, sync, system_bus};

pub use manager::ServiceManager;
use service::{ActiveState, LoadState};
use systemd_manager::SystemDManagerProxy;

mod manager;
mod service;
mod systemd_manager;

#[derive(Debug, Error)]
pub enum SystemDError {
    #[error("Failed to connect to DBus system bus")]
    DBusConnectionError,
    #[error("Failed to open `libsystemd.so.0`")]
    LibSystemDNotFound,
    #[error("DBus error: {0}")]
    DBusError(#[from] zbus::Error),
    #[error("Library loading error: {0}")]
    LibLoadingError(#[from] libloading::Error),
    #[error("IO error: {0}")]
    IoError(#[from] std::io::Error),
    #[error("Failed to open journal: {0}")]
    JournalOpenError(String),
    #[error("Seek failed: {0}")]
    JournalSeekError(String),
    #[error("Failed to add match: {0}")]
    JournalAddMatchError(String),
    #[error("Failed to add disjunction: {0}")]
    JournalAddDisjunctionError(String),
    #[error("Failed to add conjunction: {0}")]
    JournalAddConjunctionError(String),
    #[error("Failed to iterate journal entries: {0}")]
    JournalIterateError(String),
}

pub struct SystemD {
    systemd1: SystemDManagerProxy<'static>,
}

impl SystemD {
    pub fn new() -> Result<Self, SystemDError> {
        let bus = match system_bus() {
            Some(bus) => bus,
            None => {
                return Err(SystemDError::DBusConnectionError);
            }
        };

        let rt = async_runtime();
        let systemd1 = sync!(rt, SystemDManagerProxy::new(&bus))?;

        Ok(Self { systemd1 })
    }

    pub fn list_services(&self) -> Result<Vec<Service>, SystemDError> {
        let rt = async_runtime();

        let mut services = match sync!(rt, self.systemd1.list_unit_files()) {
            Ok(mut unit_files) => {
                let unit_files = unit_files
                    .drain(..)
                    .filter_map(|(mut service, _)| {
                        if !(service.ends_with(".service")
                            || service.ends_with(".mount")
                            || service.ends_with(".socket"))
                        {
                            return None;
                        }

                        let pos = match service.rfind('/') {
                            Some(pos) => pos + 1,
                            None => return Some(service),
                        };
                        service.drain(..pos);
                        Some(service.replace("@", ""))
                    })
                    .collect::<Vec<String>>();
                sync!(rt, self.systemd1.list_units_by_names(&unit_files))?
            }
            Err(_) => sync!(rt, self.systemd1.list_units())?
                .drain(..)
                .filter(|s| {
                    s.0.ends_with(".service") || s.0.ends_with(".mount") || s.0.ends_with(".socket")
                })
                .collect(),
        };

        let mut services = services
            .drain(..)
            .filter_map(
                |(
                    name,
                    description,
                    load_state,
                    active_state,
                    _sub_state,
                    _following,
                    unit_obj_path,
                    _job_id,
                    _job_type,
                    _job_obj_path,
                )| {
                    let load_state: LoadState = load_state.as_str().into();
                    if load_state == LoadState::NotFound {
                        return None;
                    }

                    let active_state: ActiveState = active_state.as_str().into();

                    Some((
                        unit_obj_path,
                        Service {
                            id: name,
                            description: if description.is_empty() {
                                None
                            } else {
                                Some(description)
                            },
                            enabled: false,
                            running: active_state == ActiveState::Active,
                            failed: active_state == ActiveState::Failed,
                            pid: None,
                            user: None,
                            group: None,
                        },
                    ))
                },
            )
            .collect::<Vec<_>>();

        let bus = match system_bus() {
            Some(bus) => bus,
            None => {
                return Err(SystemDError::DBusConnectionError);
            }
        };

        for (unit_obj_path, service) in &mut services {
            match self.update_service_properties(rt, bus, service, unit_obj_path) {
                Ok(_) => {}
                Err(e) => {
                    log::warn!("Failed to update properties for {}: {e}", service.id);
                }
            }
        }

        Ok(services.drain(..).map(|(_, service)| service).collect())
    }

    #[inline]
    fn update_service_properties(
        &self,
        rt: &Handle,
        bus: &Connection,
        service: &mut Service,
        unit_path: &OwnedObjectPath,
    ) -> Result<(), SystemDError> {
        let unit_proxy = sync!(
            rt,
            Proxy::new(
                bus,
                "org.freedesktop.systemd1",
                unit_path,
                "org.freedesktop.systemd1.Unit"
            )
        )?;

        let enabled = sync!(rt, unit_proxy.get_property::<String>("UnitFileState"))?;
        service.enabled = enabled.to_ascii_lowercase() == "enabled";

        let service_proxy = sync!(
            rt,
            Proxy::new(
                bus,
                "org.freedesktop.systemd1",
                unit_path,
                "org.freedesktop.systemd1.Service"
            )
        )?;

        let pid = sync!(rt, service_proxy.get_property::<u32>("MainPID"))?;
        let user = sync!(rt, service_proxy.get_property::<String>("User"))?;
        let group = sync!(rt, service_proxy.get_property::<String>("Group"))?;

        service.pid = if pid == 0 { None } else { Some(pid) };
        service.user = if user.is_empty() { None } else { Some(user) };
        service.group = if group.is_empty() { None } else { Some(group) };

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use test_log::test;

    #[test]
    fn test_list_services() -> Result<(), anyhow::Error> {
        let systemd = SystemD::new()?;
        let services = systemd.list_services()?;
        assert!(!services.is_empty());
        dbg!(services);

        Ok(())
    }
}
