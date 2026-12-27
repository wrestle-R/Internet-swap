use crate::model::*;
use std::{
    collections::HashMap,
    process::{Command, Stdio},
};

/// AppImage library paths belong to the GUI, never to host NetworkManager/curl.
pub fn host_command(program: &str) -> Command {
    let mut command = Command::new(program);
    for key in [
        "LD_LIBRARY_PATH",
        "LD_PRELOAD",
        "GTK_PATH",
        "GIO_EXTRA_MODULES",
        "GDK_PIXBUF_MODULE_FILE",
        "GI_TYPELIB_PATH",
        "PYTHONHOME",
        "PYTHONPATH",
        "PERL5LIB",
        "QT_PLUGIN_PATH",
        "QT_QPA_PLATFORM_PLUGIN_PATH",
    ] {
        command.env_remove(key);
    }
    if let (Some(bundle), Some(path)) = (std::env::var_os("APPDIR"), std::env::var_os("PATH")) {
        let bundle = std::path::PathBuf::from(bundle);
        let paths = std::env::split_paths(&path)
            .filter(|p| !p.starts_with(&bundle))
            .collect::<Vec<_>>();
        if let Ok(path) = std::env::join_paths(paths) {
            command.env("PATH", path);
        }
    }
    command
}

pub fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let output = host_command("timeout")
        .args(["--kill-after=2", "40", program])
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "{}: {}",
            program,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}
pub fn nm(args: &[&str]) -> Result<String, String> {
    run("nmcli", args)
}
// nmcli orders devices by state. Only bypass it when there is a single
// Wi-Fi adapter, so the preferred device on multi-radio systems stays the same.
fn single_wifi_device() -> Option<String> {
    use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
    const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
    const WIFI: u32 = 2;
    let bus = dbus::blocking::Connection::new_system().ok()?;
    let deadline = std::time::Instant::now() + WAIT;
    let (devices,): (Vec<dbus::Path<'static>>,) = bus
        .with_proxy(NM, "/org/freedesktop/NetworkManager", WAIT)
        .method_call(NM, "GetDevices", ())
        .ok()?;
    let mut wifi = None;
    for path in devices {
        let remaining = deadline.checked_duration_since(std::time::Instant::now())?;
        let device = bus.with_proxy(NM, path, remaining);
        let kind: u32 = device.get(DEVICE, "DeviceType").ok()?;
        if kind == WIFI {
            if wifi.is_some() {
                return None;
            }
            let name: String = device.get(DEVICE, "Interface").ok()?;
            if name.is_empty() {
                return None;
            }
            wifi = Some(name);
        }
    }
    wifi
}

pub fn interface() -> Result<String, String> {
    if let Some(name) = single_wifi_device() {
        return Ok(name);
    }
    nm(&["-t", "-f", "DEVICE,TYPE", "device", "status"])?
        .lines()
        .filter_map(|l| {
            let f = fields(l);
            if f.len() == 2 && !f[0].is_empty() && f[1] == "wifi" {
                Some(f[0].clone())
            } else {
                None
            }
        })
        .next()
        .ok_or("No Wi-Fi adapter found".into())
}
// Read only the current device's active profile. A vanished object or failed
// property read must fall back to nmcli, never masquerade as a lost link.
fn current_on_bus(iface: &str) -> Option<String> {
    use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
    let bus = dbus::blocking::Connection::new_system().ok()?;
    let (device,): (dbus::Path<'static>,) = bus
        .with_proxy(NM, "/org/freedesktop/NetworkManager", WAIT)
        .method_call(NM, "GetDeviceByIpIface", (iface,))
        .ok()?;
    let device = bus.with_proxy(NM, device, WAIT);
    let name: String = device
        .get("org.freedesktop.NetworkManager.Device", "Interface")
        .ok()?;
    if name != iface {
        return None;
    }
    let active: dbus::Path<'static> = device
        .get("org.freedesktop.NetworkManager.Device", "ActiveConnection")
        .ok()?;
    if &*active == "/" {
        return Some(String::new());
    }
    let uuid: String = bus
        .with_proxy(NM, active, WAIT)
        .get("org.freedesktop.NetworkManager.Connection.Active", "Uuid")
        .ok()?;
    (!uuid.is_empty()).then_some(uuid)
}

pub fn current(iface: &str) -> Result<String, String> {
    if let Some(active) = current_on_bus(iface) {
        return Ok(active);
    }
    let s = nm(&["-g", "GENERAL.CON-UUID", "device", "show", iface])?;
    Ok(if s == "--" { String::new() } else { s })
}
struct Profile {
    uuid: String,
    name: String,
    ssid: String,
}

const SETTINGS: &str = "org.freedesktop.NetworkManager.Settings";
const NM: &str = "org.freedesktop.NetworkManager";
const WAIT: std::time::Duration = std::time::Duration::from_millis(500);

// GetSettings also includes IP, proxy and other unrelated sections. Decode
// just the fields we use while the reply is borrowed, without caching profiles.
#[derive(Default)]
struct Settings {
    kind: Option<String>,
    uuid: Option<String>,
    name: Option<String>,
    ssid: Option<String>,
}

impl dbus::arg::ReadAll for Settings {
    fn read(reply: &mut dbus::arg::Iter) -> Result<Self, dbus::arg::TypeMismatchError> {
        use dbus::arg::{Dict, Iter, Variant};
        type Properties<'a> = Dict<'a, &'a str, Variant<Iter<'a>>, Iter<'a>>;
        let sections: Dict<&str, Properties, Iter> = reply.read()?;
        let mut data = Self::default();
        for (section, fields) in sections {
            if !matches!(section, "connection" | "802-11-wireless") {
                continue;
            }
            for (key, Variant(mut value)) in fields {
                match (section, key) {
                    ("connection", "type") => data.kind = value.get(),
                    ("connection", "uuid") => data.uuid = value.get(),
                    ("connection", "id") => data.name = value.get(),
                    ("802-11-wireless", "ssid") => {
                        data.ssid = value
                            .get::<&[u8]>()
                            .and_then(|bytes| std::str::from_utf8(bytes).ok())
                            .map(str::to_owned);
                    }
                    _ => {}
                }
            }
        }
        Ok(data)
    }
}

// Only read public profile settings. Never request secrets.
fn settings(bus: &dbus::blocking::Connection, path: dbus::Path<'static>) -> Option<Settings> {
    bus.with_proxy(NM, path, WAIT)
        .method_call(
            "org.freedesktop.NetworkManager.Settings.Connection",
            "GetSettings",
            (),
        )
        .ok()
}

fn profiles_on_bus(bus: &dbus::blocking::Connection) -> Option<Vec<Profile>> {
    let (paths,): (Vec<dbus::Path<'static>>,) = bus
        .with_proxy(NM, "/org/freedesktop/NetworkManager/Settings", WAIT)
        .method_call(SETTINGS, "ListConnections", ())
        .ok()?;
    let mut profiles = Vec::new();
    for path in paths {
        let data = settings(bus, path)?;
        if data.kind? != "802-11-wireless" {
            continue;
        }
        profiles.push(Profile {
            uuid: data.uuid?,
            name: data.name?,
            ssid: data.ssid?,
        });
    }
    Some(profiles)
}

fn profile_by_uuid(bus: &dbus::blocking::Connection, uuid: &str) -> Option<(String, String)> {
    let (path,) = bus
        .with_proxy(NM, "/org/freedesktop/NetworkManager/Settings", WAIT)
        .method_call(SETTINGS, "GetConnectionByUuid", (uuid,))
        .ok()?;
    let data = settings(bus, path)?;
    if data.uuid? != uuid {
        return None;
    }
    Some((data.name?, data.ssid?))
}

fn saved_profiles() -> Result<Vec<Profile>, String> {
    let mut bus = dbus::blocking::Connection::new_system().ok();
    if let Some(profiles) = bus.as_ref().and_then(profiles_on_bus) {
        return Ok(profiles);
    }
    // A disappearing or unreadable profile invalidates the whole enumeration.
    let profiles = nm(&["-t", "-f", "UUID,TYPE", "connection", "show"])?;
    let mut list = Vec::new();
    for line in profiles.lines() {
        let f = fields(line);
        if f.len() != 2 || f[1] != "802-11-wireless" {
            continue;
        }
        let (name, ssid) = if let Some(names) = bus.as_ref().and_then(|b| profile_by_uuid(b, &f[0]))
        {
            names
        } else {
            // Do not pay a D-Bus timeout for every saved profile.
            bus = None;
            let details = nm(&[
                "-g",
                "connection.id,802-11-wireless.ssid",
                "connection",
                "show",
                "uuid",
                &f[0],
            ])?;
            let mut values = details.lines();
            let name = values.next().unwrap_or("").to_string();
            let ssid = values.collect::<Vec<_>>().join("\n");
            // -g also escapes colons/backslashes; decode each returned value.
            let name = fields(&name).join(":");
            let ssid = fields(&ssid).join(":");
            (name, ssid)
        };
        list.push(Profile {
            uuid: f[0].clone(),
            name,
            ssid,
        });
    }
    Ok(list)
}

pub fn scan(iface: &str, old: &[Network]) -> Result<(Vec<Network>, String), String> {
    // Only profiles with saved credentials are eligible; never request or export passwords.
    let profiles = saved_profiles()?;
    let visible = nm(&[
        "-t",
        "-f",
        "SSID,SIGNAL,FREQ,SECURITY",
        "device",
        "wifi",
        "list",
        "ifname",
        iface,
        "--rescan",
        "auto",
    ])?;
    let active = current(iface)?;
    let mut access: HashMap<String, (u8, String)> = HashMap::new();
    for row in visible.lines() {
        let f = fields(row);
        if f.len() != 4 || f[0].is_empty() {
            continue;
        }
        // Saved open profiles remain visible in NetworkManager, but are not auto-selected.
        if f[3].is_empty() || f[3] == "--" {
            continue;
        }
        let signal = f[1].parse::<u8>().unwrap_or(0);
        let freq = f[2]
            .split_whitespace()
            .next()
            .unwrap_or("")
            .parse::<u32>()
            .unwrap_or(0);
        let band = if freq >= 5925 {
            "6 GHz"
        } else if freq >= 4900 {
            "5 GHz"
        } else if freq > 0 {
            "2.4 GHz"
        } else {
            "Wi-Fi"
        };
        if access.get(&f[0]).is_none_or(|v| signal > v.0) {
            access.insert(f[0].clone(), (signal, band.into()));
        }
    }
    let mut list = vec![];
    for Profile { uuid, name, ssid } in profiles {
        if let Some((signal, band)) = access.get(&ssid) {
            list.push(Network {
                name,
                ssid,
                signal: *signal,
                band: band.clone(),
                active: active == uuid,
                measurement: old
                    .iter()
                    .find(|n| n.uuid == uuid)
                    .and_then(|n| n.measurement.clone()),
                uuid,
            });
        }
    }
    list.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then(b.signal.cmp(&a.signal))
            .then(a.uuid.cmp(&b.uuid))
    });
    Ok((list, active))
}
pub fn activate(uuid: &str, iface: &str) -> Result<(), String> {
    nm(&[
        "--wait",
        "15",
        "connection",
        "up",
        "uuid",
        uuid,
        "ifname",
        iface,
    ])
    .map(|_| ())
}
pub fn disconnect(iface: &str) -> Result<(), String> {
    nm(&["--wait", "10", "device", "disconnect", iface]).map(|_| ())
}
pub fn health(iface: &str) -> Option<f64> {
    // HTTPS certificate checks stay enabled. Two unrelated endpoints reduce false failovers.
    for (url, expected) in [
        ("https://www.gstatic.com/generate_204", "204"),
        ("https://cp.cloudflare.com/generate_204", "204"),
    ] {
        if let Ok(s) = run(
            "curl",
            &[
                "--interface",
                iface,
                "--silent",
                "--show-error",
                "--connect-timeout",
                "2",
                "--max-time",
                "3",
                "--output",
                "/dev/null",
                "--write-out",
                "%{http_code} %{time_total}",
                url,
            ],
        ) {
            let f = s.split_whitespace().collect::<Vec<_>>();
            if f.len() == 2 && f[0] == expected {
                return f[1].parse::<f64>().ok().map(|s| s * 1000.);
            }
        }
    }
    None
}
pub fn measure(iface: &str) -> Measurement {
    let latency = health(iface);
    let mut m = Measurement {
        at: now(),
        latency,
        healthy: latency.is_some(),
        ..Default::default()
    };
    if !m.healthy {
        return m;
    }
    for upload in [false, true] {
        let mut args = vec![
            "--interface",
            iface,
            "--silent",
            "--show-error",
            "--connect-timeout",
            "3",
            "--max-time",
            "8",
            "--output",
            "/dev/null",
            "--write-out",
            "%{http_code} %{speed_download} %{speed_upload}",
        ];
        let result = if upload {
            // 256 KiB request body, generated in memory and passed on stdin, never a secret.
            use std::io::Write;
            let mut child = host_command("curl")
                .args([
                    "--interface",
                    iface,
                    "--silent",
                    "--show-error",
                    "--connect-timeout",
                    "3",
                    "--max-time",
                    "8",
                    "--output",
                    "/dev/null",
                    "--write-out",
                    "%{http_code} %{speed_upload}",
                    "--request",
                    "POST",
                    "--data-binary",
                    "@-",
                    "https://speed.cloudflare.com/__up",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn();
            match child.as_mut() {
                Ok(c) => {
                    let sent = c.stdin.take().unwrap().write_all(&vec![0u8; 262144]);
                    if sent.is_err() {
                        let _ = c.kill();
                    }
                    let o = child.unwrap().wait_with_output();
                    o.ok()
                        .filter(|o| o.status.success())
                        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                }
                Err(_) => None,
            }
        } else {
            args.push("https://speed.cloudflare.com/__down?bytes=1048576");
            run("curl", &args).ok()
        };
        if let Some(s) = result {
            let f = s.split_whitespace().collect::<Vec<_>>();
            if f.first() == Some(&"200") {
                let speed = f
                    .get(1)
                    .and_then(|x| x.parse::<f64>().ok())
                    .filter(|v| v.is_finite() && *v > 0.);
                let mbps = speed.map(|v| v * 8. / 1e6);
                if upload {
                    m.upload = mbps;
                } else {
                    m.download = mbps;
                }
            }
        }
    }
    m
}
pub fn counters(iface: &str) -> Option<(u64, u64)> {
    let read = |name| {
        std::fs::read_to_string(format!("/sys/class/net/{iface}/statistics/{name}"))
            .ok()?
            .trim()
            .parse()
            .ok()
    };
    Some((read("rx_bytes")?, read("tx_bytes")?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbus::arg::{PropMap, RefArg, Variant};

    fn property<T: RefArg + 'static>(value: T) -> Variant<Box<dyn RefArg>> {
        Variant(Box::new(value))
    }

    fn decode(wireless: PropMap) -> Settings {
        let connection = PropMap::from([
            ("type".into(), property("802-11-wireless".to_owned())),
            ("uuid".into(), property("profile-id".to_owned())),
            ("id".into(), property("Saved: café".to_owned())),
            ("timestamp".into(), property(10_u64)),
        ]);
        let ipv4 = PropMap::from([
            ("id".into(), property("unrelated".to_owned())),
            ("dns".into(), property(vec![123_u32])),
        ]);
        let reply = dbus::Message::new_signal("/", "test.Network", "Settings")
            .unwrap()
            .append1(HashMap::from([
                ("connection", connection),
                ("802-11-wireless", wireless),
                ("ipv4", ipv4),
            ]));
        reply.read_all().unwrap()
    }

    #[test]
    fn reads_the_profile_name_and_raw_wifi_name_separately() {
        let ssid = "Café: 5 GHz";
        let data = decode(PropMap::from([(
            "ssid".into(),
            property(ssid.as_bytes().to_vec()),
        )]));
        assert_eq!(data.kind.as_deref(), Some("802-11-wireless"));
        assert_eq!(data.uuid.as_deref(), Some("profile-id"));
        assert_eq!(data.name.as_deref(), Some("Saved: café"));
        assert_eq!(data.ssid.as_deref(), Some(ssid));
    }

    #[test]
    fn unreadable_wifi_names_still_require_the_fallback() {
        assert!(decode(PropMap::new()).ssid.is_none());
        for value in [property(vec![0xff_u8]), property("wrong type".to_owned())] {
            assert!(decode(PropMap::from([("ssid".into(), value)]))
                .ssid
                .is_none());
        }
    }
}
