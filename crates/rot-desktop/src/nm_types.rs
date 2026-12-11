use std::collections::HashMap;
use std::net::IpAddr;
use std::str::FromStr;

use zbus::zvariant::{OwnedValue, Value};

pub type Section = HashMap<&'static str, Value<'static>>;
pub type Settings = HashMap<&'static str, Section>;
pub type Dict = HashMap<String, HashMap<String, OwnedValue>>;

pub fn text(v: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    String::try_from(v.get(key)?.try_clone().ok()?).ok()
}

pub fn number<T: TryFrom<OwnedValue>>(v: &HashMap<String, OwnedValue>, key: &str) -> Option<T> {
    T::try_from(v.get(key)?.try_clone().ok()?).ok()
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{value:?} is not a known {what}")]
pub struct UnknownName {
    pub value: String,
    pub what: &'static str,
}

macro_rules! named_enum {
    ($ty:ident, $what:literal, { $($v:ident => $name:literal, $label:literal;)+ }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $ty { $($v),+ }

        impl $ty {
            pub const ALL: &'static [$ty] = &[$($ty::$v),+];

            pub fn name(self) -> &'static str {
                match self { $($ty::$v => $name),+ }
            }

            pub fn label(self) -> &'static str {
                match self { $($ty::$v => $label),+ }
            }
        }

        impl std::str::FromStr for $ty {
            type Err = $crate::nm_types::UnknownName;

            fn from_str(s: &str) -> Result<$ty, Self::Err> {
                $ty::ALL
                    .iter()
                    .copied()
                    .find(|v| v.name().eq_ignore_ascii_case(s.trim()))
                    .ok_or_else(|| $crate::nm_types::UnknownName {
                        value: s.to_string(),
                        what: $what,
                    })
            }
        }
    };
}

pub(crate) use named_enum;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not an address with a prefix, such as 10.0.0.2/24")]
pub struct BadCidr(pub String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cidr {
    pub addr: IpAddr,
    pub prefix: u8,
}

impl FromStr for Cidr {
    type Err = BadCidr;

    fn from_str(s: &str) -> Result<Cidr, BadCidr> {
        let bad = || BadCidr(s.trim().to_string());
        let (a, p) = s.trim().split_once('/').ok_or_else(bad)?;
        let addr: IpAddr = a.parse().map_err(|_| bad())?;
        let prefix: u8 = p.parse().map_err(|_| bad())?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        if prefix > max {
            return Err(bad());
        }
        Ok(Cidr { addr, prefix })
    }
}

impl Cidr {
    pub fn text(self) -> String {
        format!("{}/{}", self.addr, self.prefix)
    }

    pub fn contains(self, other: IpAddr) -> bool {
        match (self.addr, other) {
            (IpAddr::V4(a), IpAddr::V4(b)) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix))
                    .unwrap_or(0);
                u32::from(a) & mask == u32::from(b) & mask
            }
            (IpAddr::V6(a), IpAddr::V6(b)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix))
                    .unwrap_or(0);
                u128::from(a) & mask == u128::from(b) & mask
            }
            _ => false,
        }
    }

    pub fn is_default_route(self) -> bool {
        self.prefix == 0
    }
}

pub fn list<T: FromStr, E>(text: &str, bad: impl Fn(&str) -> E) -> Result<Vec<T>, E> {
    text.split([',', ' ', '\n'])
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| t.parse().map_err(|_| bad(t)))
        .collect()
}
