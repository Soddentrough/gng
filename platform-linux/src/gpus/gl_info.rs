/* src/gpus/gl_info.rs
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
use std::os::fd::{AsFd, BorrowedFd};
use std::sync::OnceLock;

use arrayvec::ArrayString;
use gbm::AsRaw;
use nix::libc::c_void;

use magpie_platform::gpus::{ApiVersion, OpenGLVariant};

const EGL_CONTEXT_MAJOR_VERSION_KHR: egl::EGLint = 0x3098;
const EGL_CONTEXT_MINOR_VERSION_KHR: egl::EGLint = 0x30FB;
const EGL_PLATFORM_GBM_KHR: egl::EGLenum = 0x31D7;
const EGL_OPENGL_ES3_BIT: egl::EGLint = 0x0040;

struct DrmDevice(std::fs::File);

impl AsFd for DrmDevice {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl From<std::fs::File> for DrmDevice {
    fn from(file: std::fs::File) -> Self {
        Self(file)
    }
}

impl drm::Device for DrmDevice {}

#[allow(non_snake_case)]
fn get_platform_display(dev: &gbm::Device<DrmDevice>) -> egl::EGLDisplay {
    static EGL_GET_PLATFORM_DISPLAY_FN: OnceLock<
        Option<extern "C" fn(egl::EGLenum, *mut c_void, *const egl::EGLint) -> egl::EGLDisplay>,
    > = OnceLock::new();

    let egl_get_platform_display = EGL_GET_PLATFORM_DISPLAY_FN.get_or_init(|| {
        let eglGetPlatformDisplayEXT =
            egl::get_proc_address("eglGetPlatformDisplayEXT") as *const c_void;
        if !eglGetPlatformDisplayEXT.is_null() {
            Some(unsafe { std::mem::transmute(eglGetPlatformDisplayEXT) })
        } else {
            let eglGetPlatformDisplay =
                egl::get_proc_address("eglGetPlatformDisplay") as *const c_void;
            if !eglGetPlatformDisplay.is_null() {
                Some(unsafe { std::mem::transmute(eglGetPlatformDisplay) })
            } else {
                None
            }
        }
    });

    if let Some(egl_get_platform_display) = egl_get_platform_display {
        egl_get_platform_display(
            EGL_PLATFORM_GBM_KHR,
            dev.as_raw() as *mut c_void,
            std::ptr::null(),
        )
    } else {
        egl::get_display(dev.as_raw() as *mut c_void).map_or(std::ptr::null_mut(), |d| d)
    }
}

pub unsafe fn supported_opengl_version(pci_id: &str) -> Option<(OpenGLVariant, ApiVersion)> {
    const DRI_PATH_LEN: usize = "/dev/dri/by-path/pci-".len() + 16 + "card".len();

    let pci_id = match ArrayString::<16>::from(pci_id) {
        Ok(id) => id,
        Err(_) => {
            log::warn!("PCI ID exceeds 16 characters: {}", pci_id);
            return None;
        }
    };

    let mut dri_path = ArrayString::<DRI_PATH_LEN>::new();
    let _ = write!(&mut dri_path, "/dev/dri/by-path/pci-{pci_id}-card");

    let dri_file = match std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&dri_path)
        .or({
            let mut pci_id_lower = pci_id.clone();
            for c in unsafe { pci_id_lower.as_bytes_mut() } {
                c.make_ascii_lowercase();
            }

            dri_path.clear();
            let _ = write!(&mut dri_path, "/dev/dri/by-path/pci-{pci_id_lower}-card");

            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&dri_path)
        })
        .or({
            let mut pci_id_upper = pci_id.clone();
            for c in unsafe { pci_id_upper.as_bytes_mut() } {
                c.make_ascii_uppercase();
            }

            dri_path.clear();
            let _ = write!(&mut dri_path, "/dev/dri/by-path/pci-{pci_id_upper}-card");

            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&dri_path)
        }) {
        Ok(f) => f,
        Err(e) => {
            log::debug!(
                "Failed to get OpenGL information: Failed to open {}: {}",
                dri_path,
                e
            );
            return None;
        }
    };

    let gbm_device = match gbm::Device::new(DrmDevice::from(dri_file)) {
        Err(e) => {
            log::error!("Failed to get OpenGL information: {}", e);
            return None;
        }
        Ok(gbm_device) => gbm_device,
    };

    let egl_display = get_platform_display(&gbm_device);
    if egl_display.is_null() {
        log::error!(
            "Failed to get OpenGL information: Failed to initialize an EGL display ({:X})",
            egl::get_error()
        );
        return None;
    }

    let mut egl_major = 0;
    let mut egl_minor = 0;
    if !egl::initialize(egl_display, &mut egl_major, &mut egl_minor) {
        log::error!(
            "Failed to get OpenGL information: Failed to initialize an EGL display ({:X})",
            egl::get_error()
        );
        return None;
    }

    if egl_major < 1 || (egl_major == 1 && egl_minor < 4) {
        log::error!(
            "Failed to get OpenGL information: EGL version 1.4 or higher is required to test OpenGL support"
        );
        return None;
    }

    let mut gl_api = egl::EGL_OPENGL_API;
    if !egl::bind_api(gl_api) {
        gl_api = egl::EGL_OPENGL_ES_API;
        if !egl::bind_api(gl_api) {
            log::error!(
                "Failed to get OpenGL information: Failed to bind an EGL API ({:X})",
                egl::get_error()
            );
            return None;
        }
    }

    let egl_config = if gl_api == egl::EGL_OPENGL_ES_API {
        let mut config_attribs = [
            egl::EGL_SURFACE_TYPE,
            egl::EGL_WINDOW_BIT,
            egl::EGL_RENDERABLE_TYPE,
            EGL_OPENGL_ES3_BIT,
            egl::EGL_NONE,
        ];

        let mut egl_config = egl::choose_config(egl_display, &config_attribs, 1);
        if egl_config.is_some() {
            egl_config
        } else {
            config_attribs[3] = egl::EGL_OPENGL_ES2_BIT;
            egl_config = egl::choose_config(egl_display, &config_attribs, 1);
            if egl_config.is_some() {
                egl_config
            } else {
                config_attribs[3] = egl::EGL_OPENGL_ES_BIT;
                egl::choose_config(egl_display, &config_attribs, 1)
            }
        }
    } else {
        let config_attribs = [
            egl::EGL_SURFACE_TYPE,
            egl::EGL_WINDOW_BIT,
            egl::EGL_RENDERABLE_TYPE,
            egl::EGL_OPENGL_BIT,
            egl::EGL_NONE,
        ];

        egl::choose_config(egl_display, &config_attribs, 1)
    };

    if egl_config.is_none() {
        return None;
    }
    let egl_config = match egl_config {
        Some(ec) => ec,
        None => {
            log::error!(
                "Failed to get OpenGL information: Failed to choose an EGL config ({:X})",
                egl::get_error()
            );
            return None;
        }
    };

    let mut ver_major = if gl_api == egl::EGL_OPENGL_API { 4 } else { 3 };
    let mut ver_minor = if gl_api == egl::EGL_OPENGL_API { 6 } else { 0 };

    let mut context_attribs = [
        EGL_CONTEXT_MAJOR_VERSION_KHR,
        ver_major,
        EGL_CONTEXT_MINOR_VERSION_KHR,
        ver_minor,
        egl::EGL_NONE,
    ];

    let mut egl_context;
    loop {
        egl_context = egl::create_context(
            egl_display,
            egl_config,
            egl::EGL_NO_CONTEXT,
            &context_attribs,
        );

        if egl_context.is_some() || (ver_major == 1 && ver_minor == 0) {
            break;
        }

        if ver_minor > 0 {
            ver_minor -= 1;
        } else {
            ver_major -= 1;
            ver_minor = 9;
        }

        context_attribs[1] = ver_major;
        context_attribs[3] = ver_minor;
    }

    match egl_context {
        Some(ec) => egl::destroy_context(egl_display, ec),
        None => {
            log::error!(
                "Failed to get OpenGL information: Failed to create an EGL context ({:X})",
                egl::get_error()
            );
            return None;
        }
    };

    Some((
        if gl_api != egl::EGL_OPENGL_API {
            OpenGLVariant::OpenGles
        } else {
            OpenGLVariant::OpenGl
        },
        ApiVersion {
            major: ver_major as u32,
            minor: ver_minor as u32,
            patch: None,
        },
    ))
}
