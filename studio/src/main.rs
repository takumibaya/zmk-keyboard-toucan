use std::{env, error::Error, io, process::ExitCode};
use toucan_studio_probe::connect;
use zmk_studio_api::transport::{discover_platform_ble_devices, BleDiscoveryMode};

const USAGE: &str =
    "Usage: toucan-studio-probe [discover | status <device-id> | layers <device-id> | layout <device-id>]";

fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [] => println!("{USAGE}"),
        [flag] if flag == "--help" || flag == "-h" => println!("{USAGE}"),
        [command] if command == "discover" => {
            let devices = discover_platform_ble_devices(BleDiscoveryMode::Any)?;
            if devices.is_empty() {
                return Err(io::Error::other("No ZMK Studio Bluetooth devices found; connect Toucan in macOS Bluetooth settings first").into());
            }
            for device in devices {
                let id = if cfg!(target_os = "macos") {
                    serde_json::from_str::<String>(&device.device_id)?
                } else {
                    device.device_id
                };
                println!("{}\t{}", id, device.local_name.as_deref().unwrap_or(""));
            }
        }
        [command, id] if command == "status" => {
            let mut client = connect(id)?;
            println!("Studio lock: {:?}", client.get_lock_state()?);
        }
        [command, id] if command == "layers" => {
            let mut client = connect(id)?;
            client.set_call_timeout(std::time::Duration::from_secs(15));
            let keymap = client
                .get_keymap()
                .map_err(|err| io::Error::other(format!("Could not read keymap: {err}")))?;
            for layer in keymap.layers {
                println!("{}\t{}", layer.id, layer.name);
            }
        }
        [command, id] if command == "layout" => {
            let mut client = connect(id)?;
            client.set_call_timeout(std::time::Duration::from_secs(15));
            let layouts = client.get_physical_layouts().map_err(|err| {
                io::Error::other(format!("Could not read physical layouts: {err}"))
            })?;
            println!("{layouts:#?}");
        }
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE).into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}
