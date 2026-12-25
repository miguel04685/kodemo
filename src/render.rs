//! Renderer selection: Vulkan (wgpu) when a Vulkan driver is available,
//! OpenGL (glow) otherwise. The installer and the main window use the same
//! choice, so both speed up on machines with a Vulkan GPU driver.
//!
//! `KODEMO_RENDERER=opengl` or `KODEMO_RENDERER=vulkan` forces one backend.
//! `--software` and the software setting always stay on Mesa's OpenGL
//! rasterizer, matching the existing `LIBGL_ALWAYS_SOFTWARE=1` behaviour.

use std::sync::OnceLock;

pub const RENDERER_ENV: &str = "KODEMO_RENDERER";

/// True when the user or the environment asked for the OpenGL renderer.
pub fn forced_opengl() -> bool {
    if std::env::var_os("KODEMO_FORCE_GLOW").is_some() {
        return true;
    }
    matches!(
        std::env::var(RENDERER_ENV).ok().as_deref().map(str::to_ascii_lowercase).as_deref(),
        Some("opengl" | "glow" | "gl" | "gles")
    )
}

/// True when the user explicitly asked for Vulkan, even on a software driver.
pub fn forced_vulkan() -> bool {
    matches!(
        std::env::var(RENDERER_ENV).ok().as_deref().map(str::to_ascii_lowercase).as_deref(),
        Some("vulkan" | "vk")
    )
}

/// Is a hardware Vulkan driver usable? The adapter list is checked once and
/// cached; a CPU-only driver (lavapipe) counts as "no hardware Vulkan", so
/// machines without a Vulkan GPU keep the proven OpenGL path.
pub fn vulkan_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let instance = eframe::wgpu::Instance::new(&eframe::wgpu::InstanceDescriptor {
            backends: eframe::wgpu::Backends::VULKAN,
            ..Default::default()
        });
        let adapters = instance.enumerate_adapters(eframe::wgpu::Backends::VULKAN);
        if std::env::var_os("KODEMO_DEBUG_RENDER").is_some() {
            for adapter in &adapters {
                eprintln!("Kodemo: Vulkan adapter: {:?}", adapter.get_info());
            }
        }
        adapters
            .into_iter()
            .any(|adapter| adapter.get_info().device_type != eframe::wgpu::DeviceType::Cpu)
    })
}

/// Use Vulkan for this process?
pub fn use_vulkan() -> bool {
    if forced_opengl() {
        return false;
    }
    if forced_vulkan() {
        return true;
    }
    vulkan_available()
}

pub fn software_env() -> bool {
    std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_some()
}

/// Configure `options` with the best renderer for this machine. Returns true
/// when the Vulkan (wgpu) backend was selected.
pub fn configure(options: &mut eframe::NativeOptions, software: bool, vsync: bool) -> bool {
    if software || !use_vulkan() {
        options.renderer = eframe::Renderer::Glow;
        return false;
    }
    options.renderer = eframe::Renderer::Wgpu;
    options.wgpu_options.present_mode = if vsync {
        eframe::wgpu::PresentMode::AutoVsync
    } else {
        eframe::wgpu::PresentMode::AutoNoVsync
    };
    // One queued frame gives the UI the lowest input latency the driver can
    // offer without falling back to Mailbox tearing.
    options.wgpu_options.desired_maximum_frame_latency = Some(1);
    options.wgpu_options.wgpu_setup = eframe::egui_wgpu::WgpuSetup::CreateNew(
        eframe::egui_wgpu::WgpuSetupCreateNew {
            instance_descriptor: eframe::wgpu::InstanceDescriptor {
                backends: eframe::wgpu::Backends::VULKAN,
                ..Default::default()
            },
            power_preference: eframe::wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        },
    );
    true
}

/// Start a new copy of this binary with the OpenGL renderer. Used when Vulkan
/// was selected but the driver refused a surface or device.
pub fn relaunch_with_opengl() -> bool {
    if forced_opengl() || std::env::var_os("KODEMO_SOFTWARE_CHILD").is_some() {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    std::process::Command::new(exe)
        .args(std::env::args_os().skip(1))
        .env(RENDERER_ENV, "opengl")
        .spawn()
        .is_ok()
}
