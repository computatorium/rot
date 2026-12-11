use futures_lite::future;
use rot_desktop::abus::watch;
use rot_desktop::backend::Reporter;
use rot_desktop::power::{PPD, read_profiles, rule, set_profile};
use rot_desktop::upower;
use rot_ui::Waker;
use zbus::Connection;

pub use rot_desktop::power::{Profiles, battery_text, profile_label};
pub use rot_desktop::upower::Battery;

use crate::live::{Op, Update};

pub async fn service(conn: &Connection, waker: &Waker) -> Result<(), String> {
    let profiles = async {
        let mut rep = Reporter::new("rot-settings", "power profiles");
        watch(
            conn,
            &mut rep,
            PPD,
            vec![rule(PPD)?],
            async |c: &Connection| read_profiles(c).await,
            |p| {
                waker.send_latest(
                    "profiles",
                    Update::Profiles(
                        p.ok_or_else(|| "power-profiles-daemon is not running".to_string()),
                    ),
                )
            },
        )
        .await
    };
    let battery = upower::watch_battery(conn, "rot-settings", "battery", |b| {
        waker.send_latest("battery", Update::Battery(b))
    });
    future::try_zip(profiles, battery).await.map(|_| ())
}

pub async fn act(conn: &Connection, op: &Op) -> Result<(), String> {
    let Op::Profile(name) = op else {
        return Ok(());
    };
    set_profile(conn, name).await
}
