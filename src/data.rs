use anyhow::{Context, bail};
use openxr::{Instance, Path};
use serde::Deserialize;
use std::{collections::HashMap, fmt::Display};

#[derive(Default)]
pub struct Config {
    pub actions: HashMap<String, Action>,
    pub bindings: HashMap<Path, ProfileBindings>,
}

pub type ProfileBindings = HashMap<String, Vec<Binding>>;

pub struct Binding {
    pub binding: String,
    pub path: Path,
    pub double: bool,
    pub long: bool,
}

#[derive(Debug, Deserialize)]
pub struct RawConfig {
    pub actions: HashMap<String, ActionDef>,
    pub bindings: HashMap<String, RawProfileBindings>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
#[serde(expecting = "string or object{command, args[]}")]
pub enum ActionDef {
    Simple(String),
    Detailed(Action),
}

#[derive(Debug, Deserialize)]
pub struct Action {
    pub command: String,
    pub args: Vec<String>,
}

impl Display for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&shell_words::join(
            std::iter::once(&self.command).chain(&self.args),
        ))?;
        Ok(())
    }
}

pub type RawProfileBindings = HashMap<String, BindingEntry>;

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum BindingEntry {
    Single(BindingDef),
    Multiple(Vec<BindingDef>),
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub enum BindingDef {
    Path(String),
    Detailed(RawBinding),
}

#[derive(Debug, Deserialize)]
pub struct RawBinding {
    pub binding: String,

    #[serde(default)]
    pub double: bool,

    #[serde(default)]
    pub long: bool,
}

impl Into<Vec<RawBinding>> for BindingEntry {
    fn into(self) -> Vec<RawBinding> {
        match self {
            BindingEntry::Single(binding_def) => vec![binding_def.into()],
            BindingEntry::Multiple(binding_defs) => {
                binding_defs.into_iter().map(|x| x.into()).collect()
            }
        }
    }
}

impl Into<RawBinding> for BindingDef {
    fn into(self) -> RawBinding {
        match self {
            BindingDef::Path(p) => RawBinding {
                binding: p,
                double: false,
                long: false,
            },
            BindingDef::Detailed(b) => b,
        }
    }
}

impl TryInto<Action> for ActionDef {
    type Error = anyhow::Error;
    fn try_into(self) -> anyhow::Result<Action> {
        match self {
            ActionDef::Simple(str) => {
                let mut args = shell_words::split(&str)?;
                if args.len() == 0 {
                    bail!("Command '{str}' is empty");
                }

                Ok(Action {
                    command: args.remove(0),
                    args: args,
                })
            }
            ActionDef::Detailed(action) => Ok(action),
        }
    }
}

impl RawConfig {
    /// Validate the config, invalid entries will be removed.
    pub fn validate(self, instance: &Instance) -> anyhow::Result<Config> {
        let mut new_config = Config::default();

        for (name, def) in self.actions {
            let action: Action = def.try_into()?;
            new_config.actions.insert(name, action);
        }

        for (profile, raw_bindings) in self.bindings {
            let mut bindings: ProfileBindings = Default::default();
            for (action, entries) in raw_bindings {
                if !new_config.actions.contains_key(&action) {
                    bail!("Tried to bind undefined action '{action}' (inside '{profile}')");
                }
                let entries: Vec<RawBinding> = entries.into();
                bindings.insert(
                    action,
                    entries
                        .into_iter()
                        .map(|x| {
                            Ok(Binding {
                                binding: x.binding.clone(),
                                path: instance.string_to_path(&x.binding).context(format!(
                                    "Could not read binding '{}' (inside '{}')",
                                    x.binding, profile
                                ))?,
                                double: x.double,
                                long: x.long,
                            })
                        })
                        .collect::<anyhow::Result<Vec<Binding>>>()?,
                );
            }
            new_config
                .bindings
                .insert(instance.string_to_path(&profile)?, bindings);
        }

        Ok(new_config)
    }
}
