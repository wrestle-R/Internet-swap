//! Coalesce NetworkManager changes without parsing SSIDs or spawning a monitor.
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

pub struct Changes(Arc<AtomicBool>);

impl Changes {
    pub fn listen() -> Self {
        let dirty = Arc::new(AtomicBool::new(false));
        let flag = dirty.clone();
        std::thread::spawn(move || loop {
            let _ = monitor(&flag);
            // Periodic refresh still works when the bus is unavailable.
            std::thread::sleep(Duration::from_secs(30));
        });
        Self(dirty)
    }

    pub fn take(&self) -> bool {
        self.0.swap(false, Ordering::Relaxed)
    }
}

fn monitor(dirty: &AtomicBool) -> Result<(), dbus::Error> {
    let bus = dbus::blocking::Connection::new_system()?;
    for member in [
        "DeviceAdded",
        "DeviceRemoved",
        "StateChanged",
        "NewConnection",
        "Updated",
        "Removed",
    ] {
        bus.add_match_no_cb(&format!(
            "type='signal',sender='org.freedesktop.NetworkManager',member='{member}'"
        ))?;
    }
    while let Some(message) = bus
        .channel()
        .blocking_pop_message(Duration::from_secs(3600))?
    {
        if message
            .path()
            .is_some_and(|path| path.starts_with("/org/freedesktop/NetworkManager"))
        {
            dirty.store(true, Ordering::Relaxed);
        }
    }
    Ok(())
}
