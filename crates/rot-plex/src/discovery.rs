use std::time::Duration;

use rot_sys::cancel::CancelToken;
use rot_sys::secret::Secret;

use crate::client::Client;
use crate::error::{PlexError, Result};
use crate::http::{self, Method, Request};
use crate::model::{RawConnection, RawResource};

const PROBE: Duration = Duration::from_secs(4);
const RESOURCES: &str =
    "https://plex.tv/api/v2/resources?includeHttps=1&includeRelay=1&includeIPv6=1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Route {
    Local,
    Remote,
    Relay,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    pub uri: String,
    pub route: Route,
    pub secure: bool,
}

#[derive(Clone, Debug)]
pub struct Server {
    pub name: String,
    pub machine_id: String,
    pub owned: bool,
    pub token: Secret,
    pub connections: Vec<Connection>,
}

fn connection(raw: &RawConnection) -> Option<Connection> {
    if raw.uri.is_empty() {
        return None;
    }
    let route = if raw.relay {
        Route::Relay
    } else if raw.local {
        Route::Local
    } else {
        Route::Remote
    };
    Some(Connection {
        uri: raw.uri.trim_end_matches('/').to_owned(),
        route,
        secure: raw.protocol == "https",
    })
}

fn server(raw: RawResource, account: &Secret) -> Option<Server> {
    if !raw.provides.split(',').any(|p| p.trim() == "server") {
        return None;
    }
    let mut connections: Vec<Connection> = raw
        .connections
        .iter()
        .filter(|c| !c.ipv6)
        .filter_map(connection)
        .collect();
    connections.sort_by_key(|c| (c.route, !c.secure));
    (!connections.is_empty()).then(|| Server {
        name: raw.name,
        machine_id: raw.client_identifier,
        owned: raw.owned,
        token: raw
            .access_token
            .filter(|t| !t.is_empty())
            .map_or_else(|| Secret::new(account.expose().to_owned()), Secret::new),
        connections,
    })
}

pub fn servers(client: &Client, account: &Secret, cancel: &CancelToken) -> Result<Vec<Server>> {
    let headers = client.headers(Some(account));
    let raw: Vec<RawResource> = http::json(
        &Request::new(Method::Get, RESOURCES, &headers, cancel),
        "listing servers",
    )?;
    let mut found: Vec<Server> = raw.into_iter().filter_map(|r| server(r, account)).collect();
    found.sort_by(|a, b| b.owned.cmp(&a.owned).then_with(|| a.name.cmp(&b.name)));
    Ok(found)
}

pub fn reachable(client: &Client, server: &Server, cancel: &CancelToken) -> Result<Connection> {
    let headers = client.headers(Some(&server.token));
    server
        .connections
        .iter()
        .find(|c| {
            let url = format!("{}/identity", c.uri);
            http::send(
                &Request::new(Method::Get, &url, &headers, cancel).within(PROBE),
                "probing a connection",
            )
            .is_ok()
        })
        .cloned()
        .ok_or_else(|| PlexError::NoConnection(server.name.clone()))
}
