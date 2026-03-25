use std::time::{Duration, Instant};

use openxr as xr;

pub fn is_bool(path_str: &str) -> bool {
    path_str
        .split('/')
        .next_back()
        .is_some_and(|last| matches!(last, "click" | "touch") || last.starts_with("dpad_"))
}

pub struct ClickHandler {
    long: bool,
    double: bool,

    pub action_f32: xr::Action<f32>,
    pub action_bool: xr::Action<bool>,

    previous: Instant,
    held_active: bool,
    held_inactive: bool,
}

const DOUBLE_CLICK_DURATION: Duration = Duration::from_millis(500);
const LONG_CLICK_DURATION: Duration = Duration::from_millis(1000);

impl ClickHandler {
    pub fn new(
        action_set: &xr::ActionSet,
        name: &str,
        long: bool,
        double: bool,
    ) -> anyhow::Result<Self> {
        let mut parts = vec![name];
        if long {
            parts.push("long");
        }
        if double {
            parts.push("double");
        }
        let name = parts.join("_");
        let name_f32 = format!("{name}_value");

        Ok(Self {
            double,
            long,

            action_bool: action_set.create_action(&name, &name, &[])?,
            action_f32: action_set.create_action(&name_f32, &name_f32, &[])?,

            previous: Instant::now(),
            held_active: false,
            held_inactive: false,
        })
    }

    pub fn check(
        &mut self,
        session: &xr::Session<xr::Vulkan>,
        threshold: f32,
    ) -> anyhow::Result<bool> {
        // Compute current state
        let res = self.action_bool.state(&session, xr::Path::NULL)?;
        let mut state = res.is_active && res.current_state;

        if !state {
            let res = self.action_f32.state(&session, xr::Path::NULL)?;
            state = res.is_active && res.current_state >= threshold - 0.001;
        }

        // Handle button stuff
        if !state {
            self.held_active = false;
            self.held_inactive = false;
            return Ok(false);
        }

        if self.held_active {
            return Ok(!self.long || self.previous.elapsed() > LONG_CLICK_DURATION);
        }

        if self.held_inactive {
            return Ok(false);
        }

        let passed = !self.double || self.previous.elapsed() < DOUBLE_CLICK_DURATION;

        if passed {
            self.held_active = true;
            self.held_inactive = false;
            if self.long {
                self.previous = Instant::now();
            } else {
                self.previous = Instant::now().checked_sub(Duration::from_secs(10)).unwrap();
            }
        } else if self.double {
            self.held_inactive = true;
            self.previous = Instant::now();
        }

        Ok(!self.long && passed)
    }
}

pub struct CustomClickAction {
    pub last: bool,

    pub single: ClickHandler,
    pub double: ClickHandler,
    pub long: ClickHandler,
    pub double_long: ClickHandler,
}

impl CustomClickAction {
    pub fn new(action_set: &xr::ActionSet, name: &str) -> anyhow::Result<Self> {
        let single = ClickHandler::new(action_set, name, false, false)?;
        let double = ClickHandler::new(action_set, name, false, true)?;
        let long = ClickHandler::new(action_set, name, true, false)?;
        let double_long = ClickHandler::new(action_set, name, true, true)?;

        Ok(Self {
            last: false,
            single,
            double,
            long,
            double_long,
        })
    }
    pub fn state(&mut self, session: &xr::Session<xr::Vulkan>) -> anyhow::Result<bool> {
        // TODO: make this configurable maybe?
        let threshold = if self.last {
            0.2 // release at this
        } else {
            0.5 // press at this
        };

        let out = self.single.check(&session, threshold)?
            || self.double.check(&session, threshold)?
            || self.long.check(&session, threshold)?
            || self.double_long.check(&session, threshold)?;

        Ok(out)
    }
}