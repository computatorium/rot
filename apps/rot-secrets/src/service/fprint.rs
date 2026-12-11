use std::time::Duration;

use futures_lite::{StreamExt, future};
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, proxy};

const WAIT: Duration = Duration::from_secs(30);
const MATCH: &str = "verify-match";
const RETRY: [&str; 4] = [
    "verify-retry-scan",
    "verify-swipe-too-short",
    "verify-finger-not-centered",
    "verify-remove-and-retry",
];

#[proxy(
    interface = "net.reactivated.Fprint.Manager",
    default_service = "net.reactivated.Fprint",
    default_path = "/net/reactivated/Fprint/Manager"
)]
trait Manager {
    fn get_default_device(&self) -> zbus::Result<OwnedObjectPath>;
}

#[proxy(
    interface = "net.reactivated.Fprint.Device",
    default_service = "net.reactivated.Fprint"
)]
trait Device {
    fn claim(&self, username: &str) -> zbus::Result<()>;
    fn release(&self) -> zbus::Result<()>;
    fn verify_start(&self, finger_name: &str) -> zbus::Result<()>;
    fn verify_stop(&self) -> zbus::Result<()>;
    #[zbus(signal)]
    fn verify_status(&self, result: &str, done: bool) -> zbus::Result<()>;
}

async fn outcome(device: &DeviceProxy<'_>) -> Result<(), String> {
    let mut status = device
        .receive_verify_status()
        .await
        .map_err(|e| e.to_string())?;
    device
        .verify_start("any")
        .await
        .map_err(|e| format!("the fingerprint reader cannot start: {e}"))?;
    let watch = async {
        while let Some(signal) = status.next().await {
            let Ok(args) = signal.args() else { continue };
            if args.result == MATCH {
                return Ok(());
            }
            if args.done && !RETRY.contains(&args.result) {
                return Err("the fingerprint did not match".to_string());
            }
        }
        Err("the fingerprint reader stopped answering".to_string())
    };
    let timeout = async {
        async_io::Timer::after(WAIT).await;
        Err("no finger was scanned in time".to_string())
    };
    let result = future::or(watch, timeout).await;
    let _ = device.verify_stop().await;
    result
}

async fn verify_async() -> Result<(), String> {
    let conn = Connection::system()
        .await
        .map_err(|e| format!("the system bus cannot be reached: {e}"))?;
    let manager = ManagerProxy::new(&conn).await.map_err(|e| e.to_string())?;
    let path = manager
        .get_default_device()
        .await
        .map_err(|_| "no fingerprint reader is available".to_string())?;
    let device = DeviceProxy::builder(&conn)
        .path(path)
        .map_err(|e| e.to_string())?
        .build()
        .await
        .map_err(|e| e.to_string())?;
    device
        .claim("")
        .await
        .map_err(|e| format!("the fingerprint reader is busy: {e}"))?;
    let result = outcome(&device).await;
    let _ = device.release().await;
    result
}

pub fn verify() -> Result<(), String> {
    async_io::block_on(verify_async())
}
