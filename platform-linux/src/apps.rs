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

use std::collections::HashMap;
use std::num::NonZero;
use std::path::PathBuf;

use freedesktop_icons::lookup;

use magpie_platform::apps::{App, Icon, IconKind};
use magpie_platform::processes::Process;
use magpie_platform::Mutex;

const APP_IGNORELIST: &[&str] = &[
    "guake-prefs",
    "org.codeberg.dnkl.foot-server",
    "org.codeberg.dnkl.footclient",
];

struct ProcessNewType(Process);

impl app_rummage::Process for ProcessNewType {
    fn pid(&self) -> NonZero<u32> {
        NonZero::new(self.0.pid).expect("PID must never be zero")
    }

    fn executable_path(&self) -> Option<PathBuf> {
        if self.0.exe.is_empty() {
            None
        } else {
            Some(PathBuf::from(&self.0.exe))
        }
    }

    fn name(&self) -> &str {
        &self.0.name
    }
}

pub struct AppCache {
    apps: Vec<App>,
}

impl magpie_platform::apps::AppCache for AppCache {
    fn new() -> Self
    where
        Self: Sized,
    {
        Self { apps: Vec::new() }
    }

    fn refresh(&mut self, processes: &Mutex<HashMap<u32, Process>>) {
        let start = std::time::Instant::now();

        let mut installed_apps = app_rummage::installed_apps();
        for app in APP_IGNORELIST {
            installed_apps.remove(*app);
        }

        let processes = processes
            .lock()
            .values()
            .map(|p| ProcessNewType(p.clone()))
            .collect::<Vec<_>>();
        self.apps = app_rummage::running_apps(&installed_apps, &processes)
            .drain(..)
            .map(|(app, mut pids)| App {
                id: app.id.as_ref().to_string(),
                name: app.name.as_ref().to_string(),
                icon: app.icon.as_ref().map(|icon| {
                    let icon = icon.as_ref();
                    // We can't access `/snap` when packaged as a Snap, we can go through the hostfs though.
                    // So update the icon path to reflect this change.
                    let icon = if crate::is_snap() && icon.starts_with("/snap") {
                        format!("{}{}", "/var/lib/snapd/hostfs", icon)
                    } else {
                        icon.to_string()
                    };

                    if std::fs::exists(&icon).unwrap_or(false) {
                        match std::fs::read(&icon) {
                            Ok(bytes) => Icon {
                                icon: Some(IconKind::Data(bytes)),
                            },
                            Err(e) => {
                                log::debug!(
                                    "Failed to read {} for app {}: {}",
                                    icon,
                                    app.id.as_ref().to_string(),
                                    e
                                );
                                Icon {
                                    icon: Some(IconKind::Id(icon)),
                                }
                            }
                        }
                    } else {
                        let svgfile = lookup(&icon)
                            .force_svg()
                            .with_cache()
                            .find()
                            .map(|path| std::fs::read(path).ok())
                            .flatten();

                        if let Some(bytes) = svgfile {
                            return Icon {
                                icon: Some(IconKind::Data(bytes)),
                            };
                        }

                        let pngfile = lookup(&icon)
                            .with_cache()
                            .with_size(48)
                            .find()
                            .map(|path| std::fs::read(path).ok())
                            .flatten();

                        if let Some(bytes) = pngfile {
                            return Icon {
                                icon: Some(IconKind::Data(bytes)),
                            };
                        }

                        Icon {
                            icon: Some(IconKind::Id(icon)),
                        }
                    }
                }),
                command: app
                    .exec
                    .as_ref()
                    .map(|exec| exec.as_ref().to_string())
                    .unwrap_or(String::new()),
                pids: pids.drain(..).map(NonZero::<u32>::get).collect(),
            })
            .collect();

        log::debug!(
            "PERF: Refreshed process information in {:?}",
            start.elapsed()
        );
    }

    fn cached_entries(&self) -> &[App] {
        &self.apps
    }
}
