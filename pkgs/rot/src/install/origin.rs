#[derive(Clone, Debug, PartialEq)]
pub enum Origin {
    Detected(String),
    Default(String),
    Changed(String),
}

impl Origin {
    pub fn detected(reason: impl Into<String>) -> Origin {
        Origin::Detected(reason.into())
    }

    pub fn default(reason: impl Into<String>) -> Origin {
        Origin::Default(reason.into())
    }

    pub fn tag(&self) -> &'static str {
        match self {
            Origin::Detected(_) => "detected",
            Origin::Default(_) => "default",
            Origin::Changed(_) => "changed",
        }
    }

    pub fn reason(&self) -> &str {
        match self {
            Origin::Detected(r) | Origin::Default(r) | Origin::Changed(r) => r,
        }
    }

    pub fn line(&self) -> String {
        format!("{}: {}", self.tag(), self.reason())
    }

    pub fn is_changed(&self) -> bool {
        matches!(self, Origin::Changed(_))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Suggested<T> {
    pub value: T,
    pub origin: Origin,
}

impl<T: PartialEq> Suggested<T> {
    pub fn detected(value: T, reason: impl Into<String>) -> Self {
        Suggested {
            value,
            origin: Origin::detected(reason),
        }
    }

    pub fn default(value: T, reason: impl Into<String>) -> Self {
        Suggested {
            value,
            origin: Origin::default(reason),
        }
    }

    pub fn origin_of(&self, current: &T, show: impl Fn(&T) -> String) -> Origin {
        if *current == self.value {
            self.origin.clone()
        } else {
            Origin::Changed(format!(
                "you chose this; the {} value is {}",
                self.origin.tag(),
                show(&self.value)
            ))
        }
    }
}
