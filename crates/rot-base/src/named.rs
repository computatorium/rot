use std::fmt;

pub trait Named: Copy + 'static {
    const ALL: &'static [Self];

    fn name(self) -> &'static str;

    fn parse(name: &str) -> Option<Self>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownName(pub String);

impl fmt::Display for UnknownName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown name '{}'", self.0)
    }
}

impl std::error::Error for UnknownName {}

#[macro_export]
macro_rules! named {
    ($(#[$meta:meta])* $vis:vis enum $ty:ident { $($(#[$vmeta:meta])* $var:ident = $name:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        $vis enum $ty { $($(#[$vmeta])* $var),+ }

        impl $ty {
            #[allow(dead_code)]
            pub const ALL: &'static [$ty] = &[$($ty::$var),+];

            #[allow(dead_code)]
            pub const NAMES: &'static [&'static str] = &[$($name),+];

            #[allow(dead_code)]
            pub const fn name(self) -> &'static str {
                match self { $($ty::$var => $name),+ }
            }

            #[allow(dead_code)]
            pub fn parse(name: &str) -> Option<$ty> {
                match name { $($name => Some($ty::$var),)+ _ => None }
            }
        }

        impl $crate::Named for $ty {
            const ALL: &'static [$ty] = $ty::ALL;

            fn name(self) -> &'static str {
                $ty::name(self)
            }

            fn parse(name: &str) -> Option<$ty> {
                $ty::parse(name)
            }
        }

        impl ::std::fmt::Display for $ty {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.write_str(self.name())
            }
        }

        impl ::std::str::FromStr for $ty {
            type Err = $crate::UnknownName;

            fn from_str(s: &str) -> Result<$ty, $crate::UnknownName> {
                $ty::parse(s).ok_or_else(|| $crate::UnknownName(s.to_owned()))
            }
        }

        impl From<$ty> for String {
            fn from(v: $ty) -> String {
                v.name().to_owned()
            }
        }
    };
}
