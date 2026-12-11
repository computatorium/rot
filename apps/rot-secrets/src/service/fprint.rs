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

#[derive(Debug, thiserror::Error)]
pub enum FprintError {
    #[error("the system bus cannot be reached: {0}")]
    Bus(zbus::Error),
    #[error("no fingerprint reader is available")]
    NoReader,
    #[error("the fingerprint reader is busy: {0}")]
    Busy(zbus::Error),
    #[error("the fingerprint reader cannot start: {0}")]
    Start(zbus::Error),
    #[error("the fingerprint did not match")]
    NoMatch,
    #[error("the fingerprint reader stopped answering")]
    Silent,
    #[error("no finger was scanned in time")]
    Timeout,
}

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

async fn outcome(device: &DeviceProxy<'_>) -> Result<(), FprintError> {
    let mut status = device
        .receive_verify_status()
        .await
        .map_err(FprintError::Start)?;
    device
        .verify_start("any")
        .await
        .map_err(FprintError::Start)?;
    let watch = async {
        while let Some(signal) = status.next().await {
            let Ok(args) = signal.args() else { continue };
            if args.result == MATCH {
                return Ok(());
            }
            if args.done && !RETRY.contains(&args.result) {
                return Err(FprintError::NoMatch);
            }
        }
        Err(FprintError::Silent)
    };
    let timeout = async {
        async_io::Timer::after(WAIT).await;
        Err(FprintError::Timeout)
    };
    let result = future::or(watch, timeout).await;
    let _ = device.verify_stop().await;
    result
}

async fn verify_async() -> Result<(), FprintError> {
    let conn = Connection::system().await.map_err(FprintError::Bus)?;
    let manager = ManagerProxy::new(&conn).await.map_err(FprintError::Bus)?;
    let path = manager
        .get_default_device()
        .await
        .map_err(|_| FprintError::NoReader)?;
    let device = DeviceProxy::builder(&conn)
        .path(path)
        .map_err(FprintError::Bus)?
        .build()
        .await
        .map_err(FprintError::Bus)?;
    device.claim("").await.map_err(FprintError::Busy)?;
    let result = outcome(&device).await;
    let _ = device.release().await;
    result
}

pub fn verify() -> Result<(), FprintError> {
    async_io::block_on(verify_async())
}
