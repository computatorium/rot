//! Desktop notifications (org.freedesktop.Notifications) for components
//! without a window of their own (launcher, shell modules): the way they
//! report a configuration problem (`file: key: message`).

use std::collections::HashMap;

use anyhow::{Context, Result};

/// Show a notification; blocks until the server answered (it is local and
/// answers at once). Returns the notification id.
pub fn send(app: &str, summary: &str, body: &str) -> Result<u32> {
    async_io::block_on(async {
        let conn = zbus::Connection::session()
            .await
            .context("connecting to the session bus")?;
        let hints: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
        let reply = conn
            .call_method(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                Some("org.freedesktop.Notifications"),
                "Notify",
                &(
                    app,
                    0u32,
                    "",
                    summary,
                    body,
                    Vec::<&str>::new(),
                    hints,
                    -1i32,
                ),
            )
            .await
            .context("sending the notification")?;
        let id: u32 = reply
            .body()
            .deserialize()
            .context("reading the notification id")?;
        Ok(id)
    })
}

/// Report a problem as a notification, or on stderr when no notification
/// server is reachable (one line either way).
pub fn problem(app: &str, summary: &str, body: &str) {
    if let Err(e) = send(app, summary, body) {
        eprintln!("{app}: {summary}: {body} ({e:#})");
    }
}
