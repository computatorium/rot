use std::collections::BTreeSet;

use crate::install::catalog::Catalog;
use crate::install::hardware::{Effective, HardwareChoices, Recommendations};
use crate::install::origin::Suggested;
use crate::install::probe::Probe;
use crate::install::selection::Selection;
use crate::install::settings::{Account, BootChoices, ConfigSource, LocaleChoices};
use crate::install::storage::StorageChoices;

#[derive(Clone, Debug)]
pub struct Choices {
    pub offline: bool,
    pub hardware: HardwareChoices,
    pub storage: StorageChoices,
    pub account: Account,
    pub locale: LocaleChoices,
    pub selection: Selection,
    pub boot: BootChoices,
    pub source: ConfigSource,
}

impl Choices {
    pub fn new(catalog: &Catalog, probe: &Probe, rec: &Recommendations) -> Choices {
        Choices {
            offline: false,
            hardware: HardwareChoices::default(),
            storage: StorageChoices::new(&rec.storage),
            account: Account::default(),
            locale: LocaleChoices::new(&rec.timezone.value),
            selection: Selection::new(&default_desktop(catalog, probe)),
            boot: BootChoices::default(),
            source: ConfigSource::Generated,
        }
    }

    /// After a refresh, values still equal to the old suggestion take the new one.
    pub fn follow(&mut self, old: &Recommendations, new: &Recommendations) {
        fn keep<T: PartialEq + Clone>(cur: &mut T, old: &Suggested<T>, new: &Suggested<T>) {
            if *cur == old.value {
                *cur = new.value.clone();
            }
        }
        let st = &mut self.storage;
        if st.mode == old.storage.mode.value && st.mode == new.storage.mode.value {
            keep(&mut st.disk, &old.storage.disk, &new.storage.disk);
            keep(&mut st.esp, &old.storage.esp, &new.storage.esp);
            keep(&mut st.root, &old.storage.root, &new.storage.root);
        }
        keep(&mut st.encrypt, &old.storage.encrypt, &new.storage.encrypt);
        keep(&mut self.locale.timezone, &old.timezone, &new.timezone);
    }

    pub fn effective_hardware(
        &self,
        rec: &Recommendations,
        catalog: &Catalog,
        probe: &Probe,
    ) -> Effective {
        self.hardware.effective(rec, catalog, probe)
    }

    pub fn enabled_groups(&self, catalog: &Catalog, probe: &Probe) -> BTreeSet<String> {
        let system = probe.nix_system.unwrap_or("x86_64-linux");
        let detected = probe.hardware_keys();
        self.selection
            .view(catalog, system, &detected)
            .into_iter()
            .filter(|v| v.enabled)
            .map(|v| v.group.id.clone())
            .collect()
    }
}

pub fn default_desktop(catalog: &Catalog, probe: &Probe) -> String {
    catalog
        .default_desktop(probe.nix_system.unwrap_or("x86_64-linux"))
        .map(|d| d.id.clone())
        .unwrap_or_else(|| catalog.desktops[0].id.clone())
}
