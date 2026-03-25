// Code from https://github.com/wayvr-org/wayvr/blob/a4115f5e4b4613ab085a71e7768f9b3ec139252c/wlx-common/src/config_io.rs
use log::error;
use std::{path::PathBuf, sync::LazyLock};

const FALLBACK_CONFIG_PATH: &str = "/tmp/openxr-command-runner";
static CONFIG_ROOT_PATH: LazyLock<PathBuf> = LazyLock::new(|| {
	if let Some(mut dir) = xdg::BaseDirectories::new().get_config_home() {
		dir.push(crate::APP_NAME);
		return dir;
	}
	//Return fallback config path
	error!("Err: Failed to find config path, using {FALLBACK_CONFIG_PATH}");
	PathBuf::from(&FALLBACK_CONFIG_PATH)
});

pub fn get_config_root() -> PathBuf {
	CONFIG_ROOT_PATH.clone()
}

pub fn get_config_file_path(filename: &str) -> PathBuf {
	get_config_root().join(filename)
}

pub fn load(filename: &str) -> std::io::Result<String> {
	let path = get_config_file_path(filename);
	log::info!("Loading config: {}", path.to_string_lossy());

	std::fs::read_to_string(path)
}