use anyhow::{Context, Result, bail};
use ash::vk::{self, Handle};
use log::{debug, info, warn};
use openxr::{
    self as xr, EventDataBuffer, OverlaySessionCreateFlagsEXTX, SessionCreateFlags, Version,
    sys::Handle as _,
};
use std::{collections::HashMap, ffi::CStr, process::Command};

use crate::{
    data::{Action, RawConfig},
    input::{CustomClickAction, is_bool},
};

mod data;
mod input;
mod config_io;

const APP_NAME: &str = "openxr-command-runner";
const APP_NAME_CSTR: &CStr = c"openxr-command-runner";

fn main() -> Result<()> {
    // Initialise logger — set RUST_LOG=debug for verbose output
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    info!("{APP_NAME} starting");

    run()
}

fn run() -> Result<()> {
    // Init OpenXR
    let xr_entry = unsafe { xr::Entry::load() }
        .context("Failed to load OpenXR runtime. Is Monado running (MONADO_RUNTIME env set)?")?;

    let available_extensions = xr_entry.enumerate_extensions()?;

    if !available_extensions.khr_vulkan_enable2 {
        bail!("OpenXR runtime does not support KHR_vulkan_enable2");
    }
    if !available_extensions.extx_overlay {
        bail!("OpenXR runtime does not support EXTX_overlay");
    }

    let mut enabled_extensions = xr::ExtensionSet::default();
    enabled_extensions.khr_vulkan_enable2 = true;
    enabled_extensions.khr_vulkan_enable = true;
    enabled_extensions.extx_overlay = true;

    let xr_instance = xr_entry.create_instance(
        &xr::ApplicationInfo {
            api_version: Version::new(1, 0, 32),
            application_name: APP_NAME,
            application_version: 1,
            engine_name: "none",
            engine_version: 0,
        },
        &enabled_extensions,
        &[],
    )?;

    let instance_props = xr_instance.properties()?;
    info!(
        "Connected to OpenXR runtime: {} {}",
        instance_props.runtime_name, instance_props.runtime_version
    );

    let system = xr_instance
        .system(xr::FormFactor::HEAD_MOUNTED_DISPLAY)
        .context("Failed to connect to HMD")?;

    // Init Vulkan
    let vk_target_version_xr = xr::Version::new(1, 3, 0);

    let reqs = xr_instance.graphics_requirements::<xr::Vulkan>(system)?;
    if vk_target_version_xr < reqs.min_api_version_supported
        || vk_target_version_xr.major() > reqs.max_api_version_supported.major()
    {
        bail!(
            "OpenXR runtime requires Vulkan {}-{}, but we target {}",
            reqs.min_api_version_supported,
            reqs.max_api_version_supported,
            vk_target_version_xr
        );
    }

    let vk_target_version = vk::make_api_version(0, 1, 3, 0);

    let vk_entry = unsafe { ash::Entry::load() }.context("Failed to load Vulkan")?;

    // -- Vulkan instance --
    let vk_app_info = vk::ApplicationInfo::default()
        .application_name(APP_NAME_CSTR)
        .application_version(1)
        .engine_name(c"none")
        .api_version(vk_target_version);

    let vk_instance = unsafe {
        let create_info = vk::InstanceCreateInfo::default().application_info(&vk_app_info);

        xr_instance
            .create_vulkan_instance(
                system,
                std::mem::transmute(vk_entry.static_fn().get_instance_proc_addr),
                &create_info as *const _ as *const _,
            )
            .context("XR create_vulkan_instance failed")?
            .map_err(vk::Result::from_raw)
            .context("Vulkan instance creation failed")?
    };

    let vk_instance = unsafe {
        ash::Instance::load(
            vk_entry.static_fn(),
            vk::Instance::from_raw(vk_instance as _),
        )
    };

    let vk_physical_device = unsafe {
        vk::PhysicalDevice::from_raw(
            xr_instance
                .vulkan_graphics_device(system, vk_instance.handle().as_raw() as _)
                .context("Failed to get Vulkan physical device from XR")? as _,
        )
    };

    let vk_device_props = unsafe { vk_instance.get_physical_device_properties(vk_physical_device) };
    info!(
        "Using GPU: {}",
        unsafe { CStr::from_ptr(vk_device_props.device_name.as_ptr()) }.to_string_lossy()
    );

    let vk_device = unsafe {
        let queue_info = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(0)
            .queue_priorities(&[1.0])];

        let create_info = vk::DeviceCreateInfo::default().queue_create_infos(&queue_info);

        xr_instance
            .create_vulkan_device(
                system,
                std::mem::transmute(vk_entry.static_fn().get_instance_proc_addr),
                vk_physical_device.as_raw() as _,
                &create_info as *const _ as *const _,
            )
            .context("XR create_vulkan_device failed")?
            .map_err(vk::Result::from_raw)
            .context("Vulkan device creation failed")?
    };

    let vk_device =
        unsafe { ash::Device::load(vk_instance.fp_v1_0(), vk::Device::from_raw(vk_device as _)) };

    let (xr_session, mut frame_wait, mut frame_stream) = unsafe {
        let raw_session = create_overlay_session(
            &xr_instance,
            system,
            &xr::vulkan::SessionCreateInfo {
                instance: vk_instance.handle().as_raw() as _,
                physical_device: vk_physical_device.as_raw() as _,
                device: vk_device.handle().as_raw() as _,
                queue_family_index: 0,
                queue_index: 0,
            },
        )?;

        xr::Session::<xr::Vulkan>::from_raw(xr_instance.clone(), raw_session, Box::new(()))
    };

    // Parse Config File
    let cfg_str = config_io::load("openxr_actions.json5").context("Failed to load config file.")?;
    let raw_cfg =
        serde_json5::from_str::<RawConfig>(&cfg_str).context("Failed to parse config file")?;
    let cfg = raw_cfg.validate(&xr_instance).context("Failed to validate config file")?;

    // Define OpenXR Actions
    let action_set = xr_instance.create_action_set(APP_NAME, "OpenXR Command Runner", 0)?;

    let mut actions = HashMap::<String, (CustomClickAction, Action)>::new();
    for (name, command) in cfg.actions {
        actions.insert(
            name.clone(),
            (CustomClickAction::new(&action_set, &name)?, command),
        );
    }

    // Suggest OpenXR Bindings
    for (profile, bindings) in cfg.bindings {
        let binds: Vec<_> = bindings
            .iter()
            .flat_map(|(name, paths)| {
                let action = &actions.get(name).unwrap().0;
                paths.iter().map(|bind| {
                    let handler = match (bind.double, bind.long) {
                        (false, false) => &action.single,
                        (true, false) => &action.double,
                        (false, true) => &action.long,
                        (true, true) => &action.double_long,
                    };

                    if is_bool(&bind.binding) {
                        xr::Binding::new(&handler.action_bool, bind.path)
                    } else {
                        xr::Binding::new(&handler.action_f32, bind.path)
                    }
                })
            })
            .collect();
        xr_instance.suggest_interaction_profile_bindings(profile, &binds)?;
    }

    xr_session.attach_action_sets(&[&action_set])?;

    info!("App is ready. Waiting for button presses.");

    let mut session_running = false;
    let mut event_data = EventDataBuffer::new();

    'main: loop {
        // Poll OpenXR events
        while let Some(event) = xr_instance.poll_event(&mut event_data)? {
            match event {
                xr::Event::SessionStateChanged(e) => {
                    debug!("Session state -> {:?}", e.state());
                    match e.state() {
                        xr::SessionState::READY => {
                            xr_session.begin(xr::ViewConfigurationType::PRIMARY_STEREO)?;
                            session_running = true;
                            debug!("Session started");
                        }
                        xr::SessionState::STOPPING => {
                            xr_session.end()?;
                            session_running = false;
                            debug!("Session ended");
                        }
                        xr::SessionState::EXITING | xr::SessionState::LOSS_PENDING => {
                            debug!("Runtime requested exit");
                            break 'main;
                        }
                        _ => {}
                    }
                }
                xr::Event::InstanceLossPending(_) => {
                    warn!("Instance loss pending - shutting down");
                    break 'main;
                }
                xr::Event::InteractionProfileChanged(_) => {
                    debug!("Interaction profile changed");
                }
                _ => {}
            }
        }

        if !session_running {
            std::thread::sleep(std::time::Duration::from_millis(100));
            continue;
        }

        // Wait for frame
        let frame_state = frame_wait.wait()?;
        frame_stream.begin()?;

        if frame_state.should_render {
            xr_session.sync_actions(&[(&action_set).into()])?;

            for (name, (action, command)) in &mut actions {
                let click = action.state(&xr_session).unwrap_or_default();
                if click && !action.last {
                    let child = Command::new(&command.command).args(&command.args).spawn();
                    debug!("You clicked '{name}', which should have ran '{command:?}'");
                    if let Err(e) = child {
                        warn!("Failed to execute command '{name}'! ({command}) {e}");
                    }
                }
                action.last = click;
            }
        }

        frame_stream.end(
            frame_state.predicted_display_time,
            xr::EnvironmentBlendMode::OPAQUE,
            &[],
        )?;
    }

    info!("Shutting down");

    Ok(())
}

// Code from https://github.com/wayvr-org/wayvr/blob/a4115f5e4b4613ab085a71e7768f9b3ec139252c/wayvr/src/backend/openxr/helpers.rs#L132-L162
unsafe fn create_overlay_session(
    instance: &xr::Instance,
    system: xr::SystemId,
    info: &xr::vulkan::SessionCreateInfo,
) -> Result<xr::sys::Session, xr::sys::Result> {
    let overlay = xr::sys::SessionCreateInfoOverlayEXTX {
        ty: xr::sys::SessionCreateInfoOverlayEXTX::TYPE,
        next: std::ptr::null(),
        create_flags: OverlaySessionCreateFlagsEXTX::EMPTY,
        session_layers_placement: 5,
    };
    let binding = xr::sys::GraphicsBindingVulkanKHR {
        ty: xr::sys::GraphicsBindingVulkanKHR::TYPE,
        next: (&raw const overlay).cast(),
        instance: info.instance,
        physical_device: info.physical_device,
        device: info.device,
        queue_family_index: info.queue_family_index,
        queue_index: info.queue_index,
    };
    let info = xr::sys::SessionCreateInfo {
        ty: xr::sys::SessionCreateInfo::TYPE,
        next: (&raw const binding).cast(),
        create_flags: SessionCreateFlags::default(),
        system_id: system,
    };
    let mut out = xr::sys::Session::NULL;
    let x =
        unsafe { (instance.fp().create_session)(instance.as_raw(), &raw const info, &raw mut out) };
    if x.into_raw() >= 0 { Ok(out) } else { Err(x) }
}
