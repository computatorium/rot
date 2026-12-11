use rot_kdbx::{CustomData, CustomItem, Value};
use rot_sys::secret::Secret;

use crate::edit::EntryDraft;
use crate::view::{NOTES, OTP, PASSWORD, STANDARD_FIELDS, URL, USERNAME};

pub const KEY: &str = "rot.kind";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Text,
    Multiline,
    Password,
    Url,
    Email,
    Phone,
    Totp,
    MonthYear,
    Date,
    Attachment,
    Choice(&'static [&'static str]),
}

impl Control {
    pub fn label(self) -> &'static str {
        match self {
            Control::Text => "text",
            Control::Multiline => "multiline",
            Control::Password => "password",
            Control::Url => "url",
            Control::Email => "email",
            Control::Phone => "phone",
            Control::Totp => "totp",
            Control::MonthYear => "month-year",
            Control::Date => "date",
            Control::Attachment => "attachment",
            Control::Choice(_) => "choice",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    pub name: &'static str,
    pub label: &'static str,
    pub control: Control,
    pub protected: bool,
}

impl Field {
    pub fn is_standard(&self) -> bool {
        STANDARD_FIELDS.contains(&self.name)
    }

    pub fn is_stored_as_field(&self) -> bool {
        self.control != Control::Attachment
    }

    pub fn value(&self, text: String) -> Value {
        if self.protected {
            Value::Protected(Secret::new(text))
        } else {
            Value::Plain(text)
        }
    }
}

const fn field(
    name: &'static str,
    label: &'static str,
    control: Control,
    protected: bool,
) -> Field {
    Field {
        name,
        label,
        control,
        protected,
    }
}

const NOTES_FIELD: Field = field(NOTES, "Notes", Control::Multiline, false);

const SECURITY: &[&str] = &["WPA3", "WPA2", "WPA", "WEP", "Open"];

const LOGIN: &[Field] = &[
    field(USERNAME, "Username", Control::Text, false),
    field(PASSWORD, "Password", Control::Password, true),
    field(URL, "Website", Control::Url, false),
    field(OTP, "One-time password", Control::Totp, true),
    NOTES_FIELD,
];

const NOTE: &[Field] = &[NOTES_FIELD];

const CARD: &[Field] = &[
    field("Cardholder", "Cardholder", Control::Text, false),
    field("Number", "Card number", Control::Text, true),
    field("Expiry", "Expiry", Control::MonthYear, false),
    field(
        "Verification code",
        "Verification code",
        Control::Text,
        true,
    ),
    field("PIN", "PIN", Control::Text, true),
    NOTES_FIELD,
];

const IDENTITY: &[Field] = &[
    field("First name", "First name", Control::Text, false),
    field("Last name", "Last name", Control::Text, false),
    field("Date of birth", "Date of birth", Control::Date, false),
    field("Email", "Email", Control::Email, false),
    field("Phone", "Phone", Control::Phone, false),
    field("Address", "Address", Control::Multiline, false),
    field("City", "City", Control::Text, false),
    field("Region", "Region", Control::Text, false),
    field("Postcode", "Postcode", Control::Text, false),
    field("Country", "Country", Control::Text, false),
    NOTES_FIELD,
];

const SSH_KEY: &[Field] = &[
    field("Private key", "Private key", Control::Attachment, true),
    field("Public key", "Public key", Control::Multiline, false),
    field(PASSWORD, "Passphrase", Control::Password, true),
    NOTES_FIELD,
];

const WIFI: &[Field] = &[
    field("SSID", "Network name", Control::Text, false),
    field(PASSWORD, "Password", Control::Password, true),
    field("Security", "Security", Control::Choice(SECURITY), false),
    NOTES_FIELD,
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Login,
    Note,
    Card,
    Identity,
    SshKey,
    WiFi,
}

impl Kind {
    pub const ALL: [Kind; 6] = [
        Kind::Login,
        Kind::Note,
        Kind::Card,
        Kind::Identity,
        Kind::SshKey,
        Kind::WiFi,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Kind::Login => "login",
            Kind::Note => "note",
            Kind::Card => "card",
            Kind::Identity => "identity",
            Kind::SshKey => "ssh-key",
            Kind::WiFi => "wifi",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Login => "Login",
            Kind::Note => "Secure note",
            Kind::Card => "Card",
            Kind::Identity => "Identity",
            Kind::SshKey => "SSH key",
            Kind::WiFi => "Wi-Fi",
        }
    }

    pub fn from_id(id: &str) -> Option<Kind> {
        Kind::ALL
            .into_iter()
            .find(|k| k.id().eq_ignore_ascii_case(id.trim()))
    }

    pub fn fields(self) -> &'static [Field] {
        match self {
            Kind::Login => LOGIN,
            Kind::Note => NOTE,
            Kind::Card => CARD,
            Kind::Identity => IDENTITY,
            Kind::SshKey => SSH_KEY,
            Kind::WiFi => WIFI,
        }
    }

    pub fn field(self, name: &str) -> Option<&'static Field> {
        self.fields().iter().find(|f| f.name == name)
    }

    pub fn has(self, name: &str) -> bool {
        self.field(name).is_some()
    }

    pub fn of(data: &CustomData) -> Kind {
        data.iter()
            .find(|(k, _)| k == KEY)
            .and_then(|(_, item)| Kind::from_id(&item.value))
            .unwrap_or_default()
    }

    pub(crate) fn store(self, data: &mut CustomData, at: i64) {
        data.retain(|(k, _)| k != KEY);
        if self != Kind::Login {
            data.push((
                KEY.to_string(),
                CustomItem {
                    value: self.id().to_string().into(),
                    modified: Some(at),
                },
            ));
        }
    }

    pub fn template(self) -> EntryDraft {
        let custom = self
            .fields()
            .iter()
            .filter(|f| f.is_stored_as_field() && !f.is_standard())
            .map(|f| (f.name.to_string(), f.value(String::new())))
            .collect();
        EntryDraft {
            kind: self,
            custom,
            ..EntryDraft::default()
        }
    }

    pub fn protect(self, draft: &mut EntryDraft) {
        for (name, value) in &mut draft.custom {
            if let Some(f) = self.field(name)
                && f.protected
                && !value.is_protected()
            {
                *value = f.value(value.as_str().to_string());
            }
        }
    }
}
