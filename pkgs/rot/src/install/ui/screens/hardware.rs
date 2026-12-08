use crate::install::app::{Act, App, PickKind, Screen};
use crate::install::hardware::{self, Nvidia};
use crate::install::ui::form::Item;
use crate::install::ui::theme::Tone;

use super::yes_no;

fn machine_name(app: &App, id: &Option<String>) -> String {
    match id {
        Some(id) => app
            .catalog
            .machine(id)
            .map(|m| m.name.clone())
            .unwrap_or_else(|| id.clone()),
        None => "none".to_string(),
    }
}

fn display_value(d: &Option<(String, f64)>) -> String {
    match d {
        Some((name, scale)) => format!("{scale} on {name}"),
        None => "not set".to_string(),
    }
}

fn has_nvidia(app: &App) -> bool {
    app.rec.nvidia.choices.len() > 1
        || app
            .probe
            .gpus
            .iter()
            .any(|g| g.vendor_id == crate::install::probe::nvidia::NVIDIA_VENDOR)
}

fn settings(app: &App) -> Vec<Item> {
    let rec = &app.rec;
    let eff = app
        .choices
        .effective_hardware(rec, &app.catalog, &app.probe);
    let mut v = vec![
        Item::choice(
            "Machine profile",
            machine_name(app, &eff.machine),
            Act::Pick(PickKind::Machine),
        )
        .origin(
            rec.machine
                .origin_of(&eff.machine, |m| machine_name(app, m)),
        )
        .help("Model-specific settings such as the built-in display and keyboard."),
        Item::choice("Laptop features", yes_no(&eff.laptop), Act::Laptop)
            .origin(rec.laptop.origin_of(&eff.laptop, yes_no))
            .help("Power profiles, battery status and lid handling."),
        Item::choice("Bluetooth", yes_no(&eff.bluetooth), Act::Bluetooth)
            .origin(rec.bluetooth.origin_of(&eff.bluetooth, yes_no)),
    ];
    let connector = hardware::internal_connector(&app.catalog, eff.machine.as_deref(), &app.probe);
    if connector.is_some() || eff.display.is_some() {
        v.push(
            Item::choice(
                "Display scale",
                display_value(&eff.display),
                Act::Pick(PickKind::Scale),
            )
            .origin(rec.display.origin_of(&eff.display, display_value))
            .help("Enlarges text and controls on the built-in panel in window-manager sessions. Full desktops and external monitors keep their own settings."),
        );
    }
    v
}

pub fn summary(app: &App) -> Vec<Item> {
    let mut v = settings(app);
    if has_nvidia(app) {
        let eff = app
            .choices
            .effective_hardware(&app.rec, &app.catalog, &app.probe);
        v.push(
            Item::choice(
                "Graphics driver",
                eff.nvidia.label(),
                Act::Jump(Screen::Hardware),
            )
            .origin(
                app.rec
                    .nvidia
                    .pick
                    .origin_of(&eff.nvidia, |n| n.label().to_string()),
            ),
        );
    }
    v
}

pub fn items(app: &App) -> Vec<Item> {
    let p = &app.probe;
    let rec = &app.rec;
    let eff = app.choices.effective_hardware(rec, &app.catalog, p);
    let mut v = Vec::new();
    for n in &app.hw_notes {
        v.push(Item::tone(n.clone(), Tone::Warn));
    }
    v.extend(settings(app));

    if has_nvidia(app) {
        v.push(Item::blank());
        v.push(Item::heading("NVIDIA graphics driver"));
        for n in [Nvidia::None, Nvidia::Open, Nvidia::Proprietary] {
            let offered = rec.nvidia.choices.contains(&n);
            let note = match (n, offered) {
                (Nvidia::None, _) => "",
                (_, false) => "not offered for this GPU",
                (Nvidia::Open, true) => "",
                (Nvidia::Proprietary, true) => "unfree licence",
            };
            let label = if note.is_empty() {
                n.label().to_string()
            } else {
                format!("{} ({note})", n.label())
            };
            let mut item = Item::radio(label, eff.nvidia == n, "", Act::Nvidia(n))
                .enabled(offered)
                .help(rec.nvidia.details.clone());
            if eff.nvidia == n {
                item = item.origin(rec.nvidia.pick.origin_of(&n, |x| x.label().to_string()));
            }
            v.push(item);
        }
    }
    if !rec.limitations.is_empty() || !p.problems.is_empty() {
        v.push(Item::blank());
        for l in rec.limitations.iter().chain(&p.problems) {
            v.push(Item::tone(l.clone(), Tone::Warn));
        }
    }

    v.push(Item::blank());
    v.push(Item::heading("Detected"));
    if app.probing {
        v.push(Item::tone("Reading the hardware...", Tone::Dim));
    }
    for (k, val) in hardware::detected_lines(p) {
        v.push(Item::pair(k, val));
    }
    if p.is_apple() {
        let status = match (&p.asahi_esp, crate::install::storage::apple_disk(p)) {
            (Some(u), Some((_, esp))) => {
                format!("EFI system partition {} (PARTUUID {u})", esp.path)
            }
            (Some(u), None) => format!("PARTUUID {u} named by the boot chain was not found"),
            (None, _) => "the boot chain reports no EFI system partition".to_string(),
        };
        v.push(Item::pair("Asahi boot", status));
    }
    v.push(Item::blank());
    v.push(
        Item::button("Read the hardware again", Act::Refresh)
            .help("Detect hardware and disks again (r), for example after connecting a device."),
    );
    let h = &app.choices.hardware;
    if h.machine.is_some()
        || h.laptop.is_some()
        || h.bluetooth.is_some()
        || h.nvidia.is_some()
        || h.display_scale.is_some()
    {
        v.push(
            Item::button("Use the detected settings", Act::HwReset)
                .help("Forget your changes on this page."),
        );
    }
    v
}
